use super::{
    ledger::{Effect, Error, Line, Side, post},
    settlement::account,
};
use nexus_foundation::money::Rub;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

pub async fn movement(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    seller: Uuid,
    value: i64,
    effect: Effect<'_>,
) -> Result<Uuid, Error> {
    let (from, to) = match effect {
        Effect::Release => ("hold", "available"),
        Effect::Reserve => ("available", "reserved"),
        Effect::Transfer => ("reserved", "settlement"),
        Effect::Reversal {
            reason: "release reserve",
            ..
        } => ("reserved", "available"),
        Effect::Reversal { .. } => ("available", "hold"),
        _ => return Err(Error::Invalid),
    };
    let debit = account(tx, "seller", seller, from, "credit").await?;
    let credit = if to == "settlement" {
        account(tx, "provider", Uuid::nil(), to, "debit").await?
    } else {
        account(tx, "seller", seller, to, "credit").await?
    };
    let amount = Rub::from_minor(value, "RUB").map_err(|_| Error::Invalid)?;
    post(
        tx,
        &format!("payout/{id}/{from}/{to}"),
        effect,
        &[
            Line {
                account: debit,
                side: Side::Debit,
                amount,
            },
            Line {
                account: credit,
                side: Side::Credit,
                amount,
            },
        ],
    )
    .await
}

pub async fn reserve(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    seller: Uuid,
    session: Uuid,
    outcome: &str,
) -> Result<(), Error> {
    ensure_consistent(tx).await?;
    // Одна блокировка с возвратами. Остаток читается отдельным запросом после ожидания.
    let order: Uuid = sqlx::query_scalar(
        "SELECT s.order_id FROM market.settlements s JOIN money.payouts p USING(order_id)
 WHERE p.id=$1 AND p.seller=$2 AND p.session_id=$3 FOR UPDATE OF s",
    )
    .bind(id)
    .bind(seller)
    .bind(session)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::Conflict)?;
    let (value,destination):(i64,Uuid)=sqlx::query_as("SELECT p.amount,p.destination FROM money.payouts p
 JOIN money.destinations d ON d.id=p.destination JOIN money.payable a ON a.id=p.order_id AND a.seller=p.seller
 WHERE p.id=$1 AND p.state='quote' AND p.expires_at>clock_timestamp() AND p.amount=a.available
 AND d.current_version AND d.usable_at<=now() FOR UPDATE OF p FOR SHARE OF d")
 .bind(id).fetch_optional(&mut **tx).await?.ok_or(Error::Conflict)?;
    let release = movement(tx, id, seller, value, Effect::Release).await?;
    let reserve = movement(tx, id, seller, value, Effect::Reserve).await?;
    sqlx::query("UPDATE money.payouts SET state='pending',released=$2,reserved=$3 WHERE id=$1")
        .bind(id)
        .bind(release)
        .bind(reserve)
        .execute(&mut **tx)
        .await?;
    sqlx::query("INSERT INTO mock.transfers VALUES($1,$2,$3,$4,'RUB',$5)")
        .bind(id)
        .bind(order)
        .bind(destination)
        .bind(value)
        .bind(outcome)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

// Отдельный перевод только на прежние, всё ещё действующие реквизиты.
pub async fn correct(
    tx: &mut Transaction<'_, Postgres>,
    order: Uuid,
    actor: Uuid,
    expected: i64,
    reason: &str,
) -> Result<(), Error> {
    sqlx::query(
        "SELECT s.order_id FROM market.settlements s JOIN market.orders o ON o.id=s.order_id
        WHERE s.order_id=$1 AND $2 NOT IN (o.buyer,o.seller) FOR UPDATE OF s",
    )
    .bind(order)
    .bind(actor)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::Conflict)?;
    let (seller,destination,value):(Uuid,Uuid,i64)=sqlx::query_as(
        "SELECT p.seller,p.destination,f.outstanding FROM money.payout_shortfalls f
         JOIN money.payouts p USING(order_id) JOIN money.destinations d ON d.id=p.destination AND d.seller=p.seller
         JOIN market.orders o ON o.id=f.order_id AND o.seller=p.seller
         WHERE f.order_id=$1 AND p.state='paid' AND f.outstanding=$2 AND p.completed IS NOT NULL
         AND d.current_version AND d.usable_at<=now() FOR SHARE OF d,p")
        .bind(order).bind(expected).fetch_optional(&mut **tx).await?.ok_or(Error::Conflict)?;
    ensure_consistent(tx).await?;
    let id = Uuid::now_v7();
    let released = movement(tx, id, seller, value, Effect::Release).await?;
    let reserved = movement(tx, id, seller, value, Effect::Reserve).await?;
    let completed = movement(tx, id, seller, value, Effect::Transfer).await?;
    sqlx::query("INSERT INTO mock.transfers VALUES($1,$2,$3,$4,'RUB','paid')")
        .bind(id)
        .bind(order)
        .bind(destination)
        .bind(value)
        .execute(&mut **tx)
        .await?;
    sqlx::query("INSERT INTO money.corrections(order_id,id,actor,destination,reason,amount,released,reserved,completed)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)")
        .bind(order).bind(id).bind(actor).bind(destination).bind(reason).bind(value)
        .bind(released).bind(reserved).bind(completed).execute(&mut **tx).await?;
    Ok(())
}

pub async fn ensure_consistent(tx: &mut Transaction<'_, Postgres>) -> Result<(), Error> {
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT FROM money.reconciliation WHERE NOT matched) OR EXISTS(SELECT FROM money.seller_mismatches)",
    )
    .fetch_one(&mut **tx)
    .await?
        || !super::ledger::discrepancies(tx).await?.is_empty()
    {
        return Err(Error::Conflict);
    }
    Ok(())
}
