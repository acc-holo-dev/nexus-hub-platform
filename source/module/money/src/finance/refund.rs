use super::ledger::{Effect, Error, Line, Side, post};
use nexus_foundation::money::Rub;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

// Округление накопленного итога. Последняя часть закрывает точную комиссию заказа.
pub fn allocation(before: i64, amount: i64, total: i64, fee: i64, bps: u16) -> Result<i64, Error> {
    let cumulative = |value| {
        if value == total {
            Ok(fee)
        } else {
            Rub::from_minor(value, "RUB")
                .and_then(|v| v.fee(bps))
                .map(|r| r.minor())
                .map_err(|_| Error::Invalid)
        }
    };
    Ok(cumulative(before + amount)? - cumulative(before)?)
}

pub async fn reverse(
    tx: &mut Transaction<'_, Postgres>,
    sale: Uuid,
    id: Uuid,
    actor: Uuid,
    amount: i64,
    fee: i64,
) -> Result<Option<Uuid>, Error> {
    sqlx::query("SELECT a.id FROM money.accounts a JOIN money.postings p ON p.account_id=a.id WHERE p.journal_id=$1 ORDER BY a.id FOR NO KEY UPDATE OF a").bind(sale).fetch_all(&mut **tx).await?;
    let rows: Vec<(Uuid, String, i64)> = sqlx::query_as(
        "SELECT a.id,a.bucket,b.amount_minor FROM money.postings p
 JOIN money.accounts a ON a.id=p.account_id JOIN money.balance_snapshots b ON b.account_id=a.id
 WHERE p.journal_id=$1 ORDER BY a.id FOR UPDATE OF b",
    )
    .bind(sale)
    .fetch_all(&mut **tx)
    .await?;
    if rows.len() != 3 {
        return Err(Error::Invalid);
    }
    let mut lines = Vec::new();
    for (account, bucket, balance) in rows {
        let (side, value) = match bucket.as_str() {
            "settlement" => (Side::Credit, amount),
            "hold" => (Side::Debit, amount - fee),
            "commission" => (Side::Debit, fee),
            _ => return Err(Error::Invalid),
        };
        if balance < value {
            return Ok(None);
        }
        if value > 0 {
            lines.push(Line {
                account,
                side,
                amount: Rub::from_minor(value, "RUB").map_err(|_| Error::Invalid)?,
            });
        }
    }
    post(
        tx,
        &format!("refund/{id}"),
        Effect::Reversal {
            original: sale,
            actor,
            reason: "Mock refund",
        },
        &lines,
    )
    .await
    .map(Some)
}

#[test]
fn split_minor_units() {
    let parts = allocation(0, 2, 5, 1, 1000).unwrap() + allocation(2, 3, 5, 1, 1000).unwrap();
    let full = allocation(0, 5, 5, 1, 1000).unwrap();
    assert_eq!((parts, 5 - parts, 5), (full, 5 - full, 5));
    assert_eq!(parts, 1);
}

// Mock финансирует возврат отдельно: долг площадки провайдеру, без списания у продавца.
pub async fn compensate(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    value: i64,
) -> Result<Uuid, Error> {
    let expense =
        super::settlement::account(tx, "platform", Uuid::nil(), "compensation", "debit").await?;
    let due =
        super::settlement::account(tx, "platform", Uuid::nil(), "provider_due", "credit").await?;
    let amount = Rub::from_minor(value, "RUB").map_err(|_| Error::Invalid)?;
    post(
        tx,
        &format!("compensate/{id}"),
        Effect::Compensation,
        &[
            Line {
                account: expense,
                side: Side::Debit,
                amount,
            },
            Line {
                account: due,
                side: Side::Credit,
                amount,
            },
        ],
    )
    .await
}
