use super::{authenticate, member_shell};
use crate::{
    app::App,
    view::{self, AppError, Shell},
};
use askama::Template;
use axum::{
    Form,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Export {
    csrf: String,
}

#[derive(Template)]
#[template(path = "pages/administration/finance.html")]
struct Report {
    shell: Shell,
    csrf: String,
    mode: String,
    total: i64,
    errors: i64,
    balances: i64,
    net: i64,
    held: i64,
    review: i64,
    due: i64,
    gaps: Vec<(uuid::Uuid, i64)>,
}

pub async fn page(State(app): State<App>, headers: HeaderMap) -> Result<Response, AppError> {
    report(app, headers, None).await
}

pub async fn export(
    State(app): State<App>,
    headers: HeaderMap,
    Form(f): Form<Export>,
) -> Result<Response, AppError> {
    report(app, headers, Some(f.csrf)).await
}

async fn report(
    app: App,
    headers: HeaderMap,
    export: Option<String>,
) -> Result<Response, AppError> {
    let (token, user) = authenticate(&app, &headers).await?;
    if let Some(ref proof) = export {
        super::check_csrf(&token, proof)?;
    }
    let mut tx = app.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *tx)
        .await?;
    user.lock(&mut tx).await?;
    let allowed =
        sqlx::query("SELECT account_id FROM ops.finance_owners WHERE account_id=$1 FOR SHARE")
            .bind(user.account_id())
            .fetch_optional(&mut *tx)
            .await?
            .is_some();
    sqlx::query("INSERT INTO ops.finance_access(actor,operation,allowed) VALUES($1,$2,$3)")
        .bind(user.account_id())
        .bind(if export.is_some() { "export" } else { "view" })
        .bind(allowed)
        .execute(&mut *tx)
        .await?;
    if !allowed {
        tx.commit().await?;
        return Err(AppError::NotFound);
    }
    if export.is_some() {
        // Только фиксированные категории и числа. Никаких пользовательских строк или UUID.
        let rows:Vec<(String,i64,i64,bool)>=sqlx::query_as("SELECT kind,coalesce(local_minor,-1),coalesce(mock_minor,-1),matched FROM money.reconciliation ORDER BY kind,key LIMIT 1001").fetch_all(&mut *tx).await?;
        tx.commit().await?;
        if rows.len() > 1000 {
            return Err(AppError::Invalid("Экспорт доступен до 1000 операций."));
        }
        let mut csv = String::from("kind,local_minor,mock_minor,matched\r\n");
        for (kind, local, remote, matched) in rows {
            csv.push_str(&format!("{kind},{local},{remote},{matched}\r\n"));
        }
        return Ok((
            [
                (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
                (header::CONTENT_DISPOSITION, "attachment; filename=mock.csv"),
            ],
            csv,
        )
            .into_response());
    }
    let (total, errors) = sqlx::query_as(
        "SELECT count(*),count(*) FILTER(WHERE NOT matched) FROM money.reconciliation",
    )
    .fetch_one(&mut *tx)
    .await?;
    let sellers: i64 = sqlx::query_scalar("SELECT count(*) FROM money.seller_mismatches")
        .fetch_one(&mut *tx)
        .await?;
    let balances = sellers
        + nexus_money::finance::ledger::discrepancies(&mut tx)
            .await
            .map_err(|_| AppError::Store)?
            .len() as i64;
    let (net, held) = sqlx::query_as(
        "SELECT coalesce(sum(amount_minor) FILTER(WHERE bucket='settlement'),0)::bigint,
 coalesce(sum(amount_minor) FILTER(WHERE bucket IN ('hold','available','reserved')),0)::bigint
 FROM money.balance_snapshots JOIN money.accounts ON id=account_id",
    )
    .fetch_one(&mut *tx)
    .await?;
    let gaps = sqlx::query_as(
        "SELECT order_id,outstanding FROM money.payout_shortfalls ORDER BY order_id",
    )
    .fetch_all(&mut *tx)
    .await?;
    let due=sqlx::query_scalar("SELECT coalesce(sum(amount_minor),0)::bigint FROM money.balance_snapshots JOIN money.accounts ON id=account_id WHERE bucket='provider_due'").fetch_one(&mut *tx).await?;
    let review=sqlx::query_scalar("SELECT (SELECT count(*) FROM market.refunds WHERE state IN ('review','unknown'))+(SELECT count(*) FROM money.payouts WHERE state IN ('pending','review'))").fetch_one(&mut *tx).await?;
    let mode = sqlx::query_scalar("SELECT mode FROM ops.finance_mode WHERE singleton")
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(view::render(
        StatusCode::OK,
        Report {
            shell: member_shell(&app, &user, "admin-finance").await?,
            csrf: token.csrf(),
            mode,
            total,
            errors,
            balances,
            net,
            held,
            review,
            due,
            gaps,
        },
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Correction {
    csrf: String,
    order: uuid::Uuid,
    amount: i64,
    reason: String,
}

pub async fn correct(
    State(app): State<App>,
    headers: HeaderMap,
    Form(f): Form<Correction>,
) -> Result<axum::response::Redirect, AppError> {
    let user = super::authorize(&app, &headers, &f.csrf).await?;
    let mut tx = app.pool.begin().await?;
    user.lock(&mut tx).await?;
    sqlx::query("SELECT account_id FROM ops.finance_owners WHERE account_id=$1 FOR SHARE")
        .bind(user.account_id())
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(AppError::NotFound)?;
    if f.reason.trim().is_empty()
        || f.reason.chars().count() > 500
        || super::payouts::mode(&mut tx).await? != "normal"
    {
        return Err(AppError::PayoutConflict);
    }
    nexus_money::finance::payouts::correct(
        &mut tx,
        f.order,
        user.account_id(),
        f.amount,
        f.reason.trim(),
    )
    .await
    .map_err(|e| match e {
        nexus_money::finance::ledger::Error::Conflict => AppError::PayoutConflict,
        _ => AppError::Store,
    })?;
    tx.commit().await.map_err(|_| AppError::PaymentUnknown)?;
    Ok(axum::response::Redirect::to("/admin/finance"))
}
