use super::{authenticate, authorize, member_shell};
use crate::{
    app::App,
    view::{self, AppError, Shell},
};
use askama::Template;
use axum::{
    Form,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{Redirect, Response},
};
use nexus_money::finance::{ledger::Error, payouts, reconcile};
use serde::Deserialize;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

pub async fn mode(tx: &mut Transaction<'_, Postgres>) -> Result<String, AppError> {
    Ok(
        sqlx::query_scalar("SELECT mode FROM ops.finance_mode WHERE singleton FOR SHARE")
            .fetch_one(&mut **tx)
            .await?,
    )
}

#[derive(Template)]
#[template(path = "pages/workspace/payouts.html")]
struct Page {
    shell: Shell,
    csrf: String,
    target: Option<(String, bool)>,
    items: Vec<(Uuid, String, i64)>,
    history: Vec<(Uuid, i64, String, String)>,
}

pub async fn page(State(app): State<App>, headers: HeaderMap) -> Result<Response, AppError> {
    let (token, user) = authenticate(&app, &headers).await?;
    let seller = user.account_id();
    let target=sqlx::query_as("SELECT recipient,usable_at<=now() FROM money.destinations WHERE seller=$1 AND current_version").bind(seller).fetch_optional(&app.pool).await?;
    let items = sqlx::query_as(
        "SELECT id,title,available FROM money.payable WHERE seller=$1 AND available>0 ORDER BY id",
    )
    .bind(seller)
    .fetch_all(&app.pool)
    .await?;
    let history=sqlx::query_as("SELECT p.id,p.amount,p.state,d.recipient FROM money.payouts p JOIN money.destinations d ON d.id=p.destination WHERE p.seller=$1 AND state<>'quote' ORDER BY p.id DESC").bind(seller).fetch_all(&app.pool).await?;
    Ok(view::render(
        StatusCode::OK,
        Page {
            shell: member_shell(&app, &user, "cabinet").await?,
            csrf: token.csrf(),
            target,
            items,
            history,
        },
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Destination {
    csrf: String,
    password: String,
    recipient: String,
}

pub async fn destination(
    State(app): State<App>,
    headers: HeaderMap,
    Form(f): Form<Destination>,
) -> Result<Redirect, AppError> {
    let user = authorize(&app, &headers, &f.csrf).await?;
    if !matches!(f.recipient.as_str(), "mock-a" | "mock-b") {
        return Err(AppError::PayoutConflict);
    }
    app.people.confirm_password(&user, f.password).await?;
    let seller = user.account_id();
    let mut tx = app.pool.begin().await?;
    user.lock(&mut tx).await?;
    if mode(&mut tx).await? == "recovery" {
        return Err(AppError::PayoutConflict);
    }
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,31))")
        .bind(seller.to_string())
        .execute(&mut *tx)
        .await?;
    let previous:Option<String>=sqlx::query_scalar("UPDATE money.destinations SET current_version=false WHERE seller=$1 AND current_version RETURNING recipient").bind(seller).fetch_optional(&mut *tx).await?;
    if previous.as_ref() == Some(&f.recipient) {
        return Err(AppError::PayoutConflict);
    }
    sqlx::query("INSERT INTO money.destinations(id,seller,recipient,usable_at) VALUES(gen_random_uuid(),$1,$2,now()+CASE WHEN $3 THEN interval '24 hours' ELSE interval '0' END)")
 .bind(seller).bind(f.recipient).bind(previous.is_some()).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Redirect::to("/cabinet/payouts"))
}

#[derive(Template)]
#[template(path = "pages/workspace/confirm_payout.html")]
struct Confirm {
    shell: Shell,
    csrf: String,
    id: Uuid,
    recipient: String,
    amount: i64,
    order: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    csrf: String,
    order: Option<Uuid>,
    ticket: Option<Uuid>,
    password: Option<String>,
}

pub async fn pay(
    State(app): State<App>,
    headers: HeaderMap,
    Form(f): Form<Request>,
) -> Result<Response, AppError> {
    use axum::response::IntoResponse;
    let user = authorize(&app, &headers, &f.csrf).await?;
    let seller = user.account_id();
    if f.ticket.is_some() {
        app.people
            .confirm_password(&user, f.password.ok_or(AppError::Credentials)?)
            .await?;
    }
    let mut tx = app.pool.begin().await?;
    user.lock(&mut tx).await?;
    if mode(&mut tx).await? == "recovery" {
        return Err(AppError::PayoutConflict);
    }
    if let (Some(order), None) = (f.order, f.ticket) {
        let (destination,recipient,amount):(Uuid,String,i64)=sqlx::query_as("SELECT d.id,d.recipient,a.available FROM money.payable a JOIN money.destinations d ON d.seller=a.seller
 WHERE a.id=$1 AND a.seller=$2 AND a.available>0 AND d.current_version AND d.usable_at<=now()")
 .bind(order).bind(seller).fetch_optional(&mut *tx).await?.ok_or(AppError::PayoutConflict)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO money.payouts(id,order_id,seller,destination,session_id,amount,expires_at)
 VALUES(gen_random_uuid(),$1,$2,$3,$4,$5,now()+interval '5 minutes') RETURNING id",
        )
        .bind(order)
        .bind(seller)
        .bind(destination)
        .bind(user.session_id)
        .bind(amount)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        return Ok(view::render(
            StatusCode::OK,
            Confirm {
                shell: member_shell(&app, &user, "cabinet").await?,
                csrf: f.csrf,
                id,
                recipient,
                amount,
                order,
            },
        ));
    }
    let (None, Some(id)) = (f.order, f.ticket) else {
        return Err(AppError::PayoutConflict);
    };
    let outcome = std::env::var("NEXUS_MOCK_PAYOUT").unwrap_or_else(|_| "paid".into());
    let actual = match outcome.as_str() {
        "timeout" | "paid" => "paid",
        "declined" => "declined",
        _ => "unsupported",
    };
    payouts::reserve(&mut tx, id, seller, user.session_id, actual)
        .await
        .map_err(|e| match e {
            Error::Conflict => AppError::PayoutConflict,
            _ => AppError::Store,
        })?;
    tx.commit().await.map_err(|_| AppError::PaymentUnknown)?;
    if outcome != "timeout" {
        reconcile::reconcile(&app.pool, id)
            .await
            .map_err(|_| AppError::PaymentUnknown)?;
    }
    Ok(Redirect::to("/cabinet/payouts").into_response())
}
