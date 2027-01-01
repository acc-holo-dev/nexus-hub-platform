//! Все записи входят в транзакцию вызывающего сценария. Результат окончателен только после COMMIT.
use nexus_foundation::money::Rub;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

#[derive(Debug)]
pub enum Error {
    Invalid,
    Conflict,
    Database(sqlx::Error),
}

impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Debit,
    Credit,
}

impl Side {
    fn name(self) -> &'static str {
        match self {
            Self::Debit => "debit",
            Self::Credit => "credit",
        }
    }
}

#[derive(Clone, Copy)]
pub struct Line {
    pub account: Uuid,
    pub side: Side,
    pub amount: Rub,
}

pub enum Effect<'a> {
    Compensation,
    Sale,
    Release,
    Reserve,
    Transfer,
    Fee,
    Reversal {
        original: Uuid,
        actor: Uuid,
        reason: &'a str,
    },
}

pub async fn post(
    tx: &mut Transaction<'_, Postgres>,
    key: &str,
    effect: Effect<'_>,
    lines: &[Line],
) -> Result<Uuid, Error> {
    if key.trim().is_empty() || key.chars().count() > 200 || !(2..=128).contains(&lines.len()) {
        return Err(Error::Invalid);
    }
    let (kind, original, actor, reason) = match effect {
        Effect::Compensation => ("mock_compensation", None, None, None),
        Effect::Sale => ("mock_sale", None, None, None),
        Effect::Release => ("mock_release", None, None, None),
        Effect::Reserve => ("mock_reserve", None, None, None),
        Effect::Transfer => ("mock_transfer", None, None, None),
        Effect::Fee => ("mock_fee", None, None, None),
        Effect::Reversal {
            original,
            actor,
            reason,
        } => {
            if reason.trim().is_empty() || reason.chars().count() > 500 {
                return Err(Error::Invalid);
            }
            ("mock_reversal", Some(original), Some(actor), Some(reason))
        }
    };
    let mut canonical = lines.to_vec();
    canonical.sort_unstable_by_key(|line| line.account);
    if canonical.windows(2).any(|p| p[0].account == p[1].account) {
        return Err(Error::Invalid);
    }
    let mut totals = [0_i64; 2];
    for line in &canonical {
        if line.amount.minor() == 0 {
            return Err(Error::Invalid);
        }
        let total = &mut totals[usize::from(line.side == Side::Credit)];
        *total = total
            .checked_add(line.amount.minor())
            .ok_or(Error::Invalid)?;
    }
    if totals[0] != totals[1] {
        return Err(Error::Invalid);
    }
    let id:Option<Uuid>=sqlx::query_scalar(
        "INSERT INTO money.journal(id,currency,effect_kind,effect_key,length,reversal_of,actor_id,reason)
         VALUES($1,'RUB',$2,$3,$4,$5,$6,$7)
         ON CONFLICT(effect_kind,effect_key) DO NOTHING RETURNING id"
    ).bind(Uuid::now_v7()).bind(kind).bind(key).bind(canonical.len() as i32)
     .bind(original).bind(actor).bind(reason).fetch_optional(&mut **tx).await?;

    if let Some(id) = id {
        for (index, line) in canonical.iter().enumerate() {
            sqlx::query(
                "INSERT INTO money.postings(journal_id,seq,account_id,currency,side,amount_minor)
                         VALUES($1,$2,$3,'RUB',$4,$5)",
            )
            .bind(id)
            .bind((index + 1) as i32)
            .bind(line.account)
            .bind(line.side.name())
            .bind(line.amount.minor())
            .execute(&mut **tx)
            .await?;
        }
        return Ok(id);
    }
    // Отдельный SELECT видит победителя конкурирующей вставки при READ COMMITTED.
    let rows: Vec<(Uuid, Uuid, String, i64)> = sqlx::query_as(
        "SELECT j.id,p.account_id,p.side,p.amount_minor FROM money.journal j
         JOIN money.postings p ON p.journal_id=j.id
         WHERE j.effect_kind=$1 AND j.effect_key=$2 AND j.currency='RUB'
           AND j.reversal_of IS NOT DISTINCT FROM $3 AND j.actor_id IS NOT DISTINCT FROM $4
           AND j.reason IS NOT DISTINCT FROM $5 ORDER BY p.account_id",
    )
    .bind(kind)
    .bind(key)
    .bind(original)
    .bind(actor)
    .bind(reason)
    .fetch_all(&mut **tx)
    .await?;
    if rows.len() != canonical.len()
        || rows
            .iter()
            .zip(&canonical)
            .any(|((_, account, side, amount), line)| {
                *account != line.account
                    || side != line.side.name()
                    || *amount != line.amount.minor()
            })
    {
        return Err(Error::Conflict);
    }
    Ok(rows[0].0)
}

/// Сравнение на одном снимке, включая счета без движения. История остаётся неизменной.
pub async fn discrepancies(tx: &mut Transaction<'_, Postgres>) -> Result<Vec<Uuid>, Error> {
    Ok(sqlx::query_scalar(
        "SELECT r.account_id FROM money.rebuilt_balances r LEFT JOIN money.balance_snapshots s USING(account_id)
         WHERE r.revision <> COALESCE(s.revision,0) OR r.amount_minor <> COALESCE(s.amount_minor,0)
         ORDER BY r.account_id"
    ).fetch_all(&mut **tx).await?)
}
