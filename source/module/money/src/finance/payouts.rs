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
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT FROM money.reconciliation WHERE NOT matched)",
    )
    .fetch_one(&mut **tx)
    .await?
        || !super::ledger::discrepancies(tx).await?.is_empty()
    {
        return Err(Error::Conflict);
    }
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
