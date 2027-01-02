use crate::{app::App, http::authorize, view::AppError};
use axum::{
    Form,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::Redirect,
};
use nexus_money::finance::refund::{allocation, reverse};
use serde::Deserialize;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    csrf: String,
    client_key: Uuid,
    amount: i64,
    reason: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    csrf: String,
    action: String,
    reason: String,
}

async fn log(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    actor: Uuid,
    action: &str,
    reason: &str,
) -> Result<(), AppError> {
    sqlx::query("INSERT INTO ops.refund_events(refund_id,actor,action,reason) VALUES($1,$2,$3,$4)")
        .bind(id)
        .bind(actor)
        .bind(action)
        .bind(reason)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub async fn claim(
    State(app): State<App>,
    Path(order): Path<Uuid>,
    headers: HeaderMap,
    Form(f): Form<Claim>,
) -> Result<Redirect, AppError> {
    let user = authorize(&app, &headers, &f.csrf).await?;
    let reason = f.reason.trim();
    if f.amount <= 0 || reason.is_empty() || reason.chars().count() > 500 {
        return Err(AppError::Invalid("Укажите сумму в копейках и причину."));
    }
    let mut tx = app.pool.begin().await?;
    user.lock(&mut tx).await?;
    let total: i64 = sqlx::query_scalar(
        "SELECT o.amount FROM market.orders o JOIN market.settlements s ON s.order_id=o.id
 WHERE o.id=$1 AND o.buyer=$2 FOR UPDATE OF s",
    )
    .bind(order)
    .bind(user.account_id())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::NotFound)?;
    let prior: Option<(i64, String)> = sqlx::query_as(
        "SELECT amount,reason FROM market.refunds WHERE order_id=$1 AND client_key=$2",
    )
    .bind(order)
    .bind(f.client_key)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((value, note)) = prior {
        if value != f.amount || note != reason {
            return Err(AppError::RefundConflict);
        }
    } else {
        let reserved: Option<i64> = sqlx::query_scalar(
            "SELECT coalesce(reserved,0) FROM market.refund_totals WHERE order_id=$1",
        )
        .bind(order)
        .fetch_optional(&mut *tx)
        .await?;
        if f.amount > total - reserved.unwrap_or(0) {
            return Err(AppError::RefundConflict);
        }
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO market.refunds(id,order_id,client_key,amount,reason) VALUES($1,$2,$3,$4,$5)")
 .bind(id).bind(order).bind(f.client_key).bind(f.amount).bind(reason).execute(&mut *tx).await?;
        log(&mut tx, id, user.account_id(), "open", reason).await?;
    }
    tx.commit().await.map_err(|_| AppError::PaymentUnknown)?;
    Ok(Redirect::to(&format!("/cabinet/orders/{order}")))
}

pub async fn resolve(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Form(f): Form<Decision>,
) -> Result<Redirect, AppError> {
    let user = authorize(&app, &headers, &f.csrf).await?;
    let actor = user.account_id();
    let mut tx = app.pool.begin().await?;
    user.lock(&mut tx).await?;
    if f.reason.trim().is_empty() || f.reason.chars().count() > 500 {
        return Err(AppError::Invalid("Укажите основание решения."));
    }
    sqlx::query("SELECT account_id FROM ops.refund_reviewers WHERE account_id=$1 FOR SHARE")
        .bind(actor)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(AppError::NotFound)?;
    let (order,sale,receipt,total,commission,bps):(Uuid,Uuid,Uuid,i64,i64,i32)=sqlx::query_as(
 "SELECT o.id,s.sale,s.receipt,o.amount,o.fee,o.bps FROM market.refunds r JOIN market.settlements s USING(order_id)
 JOIN market.orders o ON o.id=s.order_id WHERE r.id=$1 AND $2 NOT IN (o.buyer,o.seller) FOR UPDATE OF s")
 .bind(id).bind(actor).fetch_optional(&mut *tx).await?.ok_or(AppError::NotFound)?;
    let (state, amount, prior): (String, i64, Option<String>) =
        sqlx::query_as("SELECT state,amount,decision FROM market.refunds WHERE id=$1 FOR UPDATE")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    let action = f.action.as_str();
    let mode = crate::http::payouts::mode(&mut tx).await?;
    if mode == "recovery" && action != "reconcile" {
        return Err(AppError::RefundConflict);
    }
    let transferred:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM money.payouts WHERE order_id=$1 AND state IN ('paid','review','pending'))").bind(order).fetch_one(&mut *tx).await?;
    if prior.as_deref() == Some(action) && !(action == "reconcile" && state == "review") {
        return Ok(Redirect::to("/admin/disputes"));
    }
    if matches!(action, "compensate" | "dismiss") {
        if mode != "normal" || state != "review" || !transferred {
            return Err(AppError::RefundConflict);
        }
        sqlx::query("SELECT account_id FROM ops.finance_owners WHERE account_id=$1 FOR SHARE")
            .bind(actor)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(AppError::NotFound)?;
        sqlx::query(
            "SELECT id FROM money.payouts WHERE order_id=$1 AND state='paid'
            AND NOT EXISTS(SELECT FROM mock.refunds WHERE id=$2) FOR SHARE",
        )
        .bind(order)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(AppError::RefundConflict)?;
        nexus_money::finance::payouts::ensure_consistent(&mut tx)
            .await
            .map_err(|_| AppError::RefundConflict)?;
    }
    let mut journal = None;
    let mut fee = None;
    let next = match (state.as_str(), action) {
        ("review", "dismiss") if prior.as_deref() != Some("bank_paid") => "rejected",
        ("review", "compensate") => {
            let channel = if prior.as_deref() == Some("bank_paid") {
                "bank"
            } else {
                "refund"
            };
            sqlx::query("INSERT INTO mock.refunds(id,receipt,amount,channel) VALUES($1,$2,$3,$4)")
                .bind(id)
                .bind(receipt)
                .bind(amount)
                .bind(channel)
                .execute(&mut *tx)
                .await?;
            journal = Some(
                nexus_money::finance::refund::compensate(&mut tx, id, amount)
                    .await
                    .map_err(|_| AppError::Store)?,
            );
            fee = Some(0);
            let paid: i64 = sqlx::query_scalar(
                "SELECT coalesce(paid,0) FROM market.refund_totals WHERE order_id=$1",
            )
            .bind(order)
            .fetch_one(&mut *tx)
            .await?;
            if paid + amount == total {
                sqlx::query("UPDATE market.entitlements SET revoked_at=now() WHERE order_id=$1 AND revoked_at IS NULL").bind(order).execute(&mut *tx).await?;
            }
            "paid"
        }
        ("disputed", "reject") | ("bank", "bank_denied") => "rejected",
        ("disputed", "bank_open") => "bank",
        ("disputed", "approve" | "timeout") | ("bank", "bank_paid") if transferred => "review",
        ("review", "reconcile") if transferred => return Err(AppError::RefundConflict),
        ("disputed", "unsupported") => "review",
        ("disputed", "approve" | "timeout")
        | ("bank", "bank_paid")
        | ("unknown" | "review", "reconcile") => {
            // Реестр Mock фиксирует факт даже при потере ответа. Сверка не отправляет деньги повторно.
            if action != "reconcile" {
                sqlx::query(
                    "INSERT INTO mock.refunds(id,receipt,amount,channel) VALUES($1,$2,$3,$4)",
                )
                .bind(id)
                .bind(receipt)
                .bind(amount)
                .bind(if action == "bank_paid" {
                    "bank"
                } else {
                    "refund"
                })
                .execute(&mut *tx)
                .await?;
            }
            let verified: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT FROM mock.refunds WHERE id=$1 AND receipt=$2 AND amount=$3)",
            )
            .bind(id)
            .bind(receipt)
            .bind(amount)
            .fetch_one(&mut *tx)
            .await?;
            if action == "timeout" {
                "unknown"
            } else if !verified {
                return Err(AppError::RefundConflict);
            } else {
                let paid: i64 = sqlx::query_scalar(
                    "SELECT coalesce(paid,0) FROM market.refund_totals WHERE order_id=$1",
                )
                .bind(order)
                .fetch_one(&mut *tx)
                .await?;
                let share = allocation(paid, amount, total, commission, bps as u16)
                    .map_err(|_| AppError::Store)?;
                journal = reverse(&mut tx, sale, id, actor, amount, share)
                    .await
                    .map_err(|_| AppError::Store)?;
                if journal.is_some() {
                    fee = Some(share);
                    if paid + amount == total {
                        sqlx::query("UPDATE market.entitlements SET revoked_at=now() WHERE order_id=$1 AND revoked_at IS NULL").bind(order).execute(&mut *tx).await?;
                    }
                    "paid"
                } else {
                    "review"
                }
            }
        }
        _ => return Err(AppError::RefundConflict),
    };
    sqlx::query(
        "UPDATE market.refunds SET actor=$2,decision=$3,state=$4,journal_id=$5,fee=$6 WHERE id=$1",
    )
    .bind(id)
    .bind(actor)
    .bind(action)
    .bind(next)
    .bind(journal)
    .bind(fee)
    .execute(&mut *tx)
    .await?;
    log(&mut tx, id, actor, action, &f.reason).await?;
    tx.commit().await.map_err(|_| AppError::PaymentUnknown)?;
    Ok(Redirect::to("/admin/disputes"))
}

#[derive(askama::Template)]
#[template(path = "pages/administration/disputes.html")]
struct Queue {
    shell: crate::view::Shell,
    csrf: String,
    items: nexus_foundation::Page<(Uuid, String, i64, String, String)>,
}

pub async fn queue(
    State(app): State<App>,
    headers: HeaderMap,
    axum::extract::Query(page): axum::extract::Query<nexus_foundation::Pagination>,
) -> Result<axum::response::Response, AppError> {
    let (token, user) = crate::http::authenticate(&app, &headers).await?;
    let actor = user.account_id();
    let mut tx = app.pool.begin().await?;
    user.lock(&mut tx).await?;
    if sqlx::query("SELECT account_id FROM ops.refund_reviewers WHERE account_id=$1 FOR SHARE")
        .bind(actor)
        .fetch_optional(&mut *tx)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound);
    }
    let (at, id, limit) = page.bounds();
    let rows=sqlx::query_as("SELECT r.id,o.title,r.amount,r.reason,
 CASE WHEN r.state='review' AND EXISTS(SELECT FROM money.payouts p WHERE p.order_id=r.order_id AND p.state='paid')
 AND EXISTS(SELECT FROM ops.finance_owners WHERE account_id=$1) THEN
 CASE WHEN r.decision='bank_paid' THEN 'bank_after' ELSE 'after' END ELSE r.state END,
 (extract(epoch FROM r.created_at)*1000000)::bigint
 FROM market.refunds r JOIN market.orders o ON o.id=r.order_id
 WHERE $1 NOT IN (o.buyer,o.seller) AND r.state NOT IN ('paid','rejected')
 AND ($2::bigint IS NULL OR (r.created_at,r.id)>(TIMESTAMPTZ 'epoch'+$2::bigint*interval '1 microsecond',$3::uuid))
 ORDER BY r.created_at,r.id LIMIT $4")
 .bind(actor).bind(at).bind(id).bind(limit).fetch_all(&mut *tx).await?;
    let items =
        nexus_foundation::Page::from_rows(rows, |(id, title, amount, reason, state, at)| {
            ((id, title, amount, reason, state), at, id)
        });
    tx.commit().await?;
    Ok(crate::view::render(
        StatusCode::OK,
        Queue {
            shell: crate::http::member_shell(&app, &user, "admin-disputes").await?,
            csrf: token.csrf(),
            items,
        },
    ))
}
