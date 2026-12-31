use super::ledger::{Effect, Error, Line, Side, post};
use nexus_foundation::money::Rub;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

pub(super) async fn account(
    tx: &mut Transaction<'_, Postgres>,
    kind: &str,
    owner: Uuid,
    bucket: &str,
    side: &str,
) -> Result<Uuid, Error> {
    sqlx::query(
        "INSERT INTO money.accounts(id,owner_kind,owner_id,currency,bucket,origin,normal_side)
 VALUES(gen_random_uuid(),$1,$2,'RUB',$3,'mock',$4) ON CONFLICT DO NOTHING",
    )
    .bind(kind)
    .bind(owner)
    .bind(bucket)
    .bind(side)
    .execute(&mut **tx)
    .await?;
    Ok(sqlx::query_scalar(
        "SELECT id FROM money.accounts WHERE owner_kind=$1 AND owner_id=$2
 AND currency='RUB' AND bucket=$3 AND origin='mock' AND normal_side=$4",
    )
    .bind(kind)
    .bind(owner)
    .bind(bucket)
    .bind(side)
    .fetch_one(&mut **tx)
    .await?)
}

pub async fn sale(
    tx: &mut Transaction<'_, Postgres>,
    order: Uuid,
    seller: Uuid,
    total: i64,
    fee: i64,
) -> Result<(Uuid, Uuid), Error> {
    let rub = |v| Rub::from_minor(v, "RUB").map_err(|_| Error::Invalid);
    let gross = rub(total)?;
    let cost = gross.fee(366).map_err(|_| Error::Invalid)?;
    let provider = account(tx, "provider", Uuid::nil(), "settlement", "debit").await?;
    let commission = account(tx, "platform", Uuid::nil(), "commission", "credit").await?;
    let acquiring = account(tx, "platform", Uuid::nil(), "acquiring", "debit").await?;
    let hold = account(tx, "seller", seller, "hold", "credit").await?;
    let key = format!("order/{order}");
    let sale = post(
        tx,
        &key,
        Effect::Sale,
        &[
            Line {
                account: provider,
                side: Side::Debit,
                amount: gross,
            },
            Line {
                account: commission,
                side: Side::Credit,
                amount: rub(fee)?,
            },
            Line {
                account: hold,
                side: Side::Credit,
                amount: rub(total - fee)?,
            },
        ],
    )
    .await?;
    let expense = post(
        tx,
        &key,
        Effect::Fee,
        &[
            Line {
                account: acquiring,
                side: Side::Debit,
                amount: cost,
            },
            Line {
                account: provider,
                side: Side::Credit,
                amount: cost,
            },
        ],
    )
    .await?;
    Ok((sale, expense))
}
