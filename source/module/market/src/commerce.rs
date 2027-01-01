pub mod buyer;
pub mod entitlements;
use crate::resources::Error;
use nexus_foundation::money::Rub;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

pub const LICENSE: &str = "Mock v2 · личное использование и повторное скачивание только этой версии без ограничения срока до отзыва права или блокировки";
pub const PRICE: i64 = 100_000;

#[derive(sqlx::FromRow)]
pub struct Offer {
    pub id: Uuid,
    pub title: String,
}

// Один фильтр витрины и ссылки на актуальную версию в библиотеке.
pub(super) const OFFER_RULE: &str = "v.state='offered' AND v.delivery='entitled'
 AND NOT EXISTS (SELECT FROM market.antivirus_events e WHERE e.sha256=v.sha256 AND e.verdict='found'
 AND NOT EXISTS (SELECT FROM market.antivirus_reviews WHERE detection=e.event_id))
 AND p.owner_id<>$1 AND a.status='active' AND a.email_verified_at IS NOT NULL AND p.game='mta'";

pub async fn offers(
    pool: &PgPool,
    buyer: Uuid,
    version: Option<Uuid>,
) -> Result<Vec<Offer>, Error> {
    Ok(sqlx::query_as(&format!(
        "SELECT v.id,p.title FROM market.versions v JOIN market.products p ON p.id=v.product_id
 JOIN people.accounts a ON a.id=p.owner_id WHERE ({OFFER_RULE}) AND ($2::uuid IS NULL OR v.id=$2)
 ORDER BY v.published_at DESC,v.id DESC LIMIT 50"
    ))
    .bind(buyer)
    .bind(version)
    .fetch_all(pool)
    .await?)
}

#[derive(sqlx::FromRow)]
pub struct Order {
    pub id: Uuid,
    pub version_id: Uuid,
    pub title: String,
    pub license: String,
    pub amount: i64,
    pub currency: String,
    pub fee: i64,
    pub bps: i32,
}

pub async fn owned(pool: &PgPool, buyer: Uuid, id: Uuid) -> Result<Order, Error> {
    sqlx::query_as("SELECT id,version_id,title,license,amount,currency,fee,bps FROM market.orders WHERE buyer=$1 AND id=$2")
.bind(buyer).bind(id).fetch_optional(pool).await?.ok_or(Error::NotFound)
}

// Повтор сверяется с принятым снимком даже после смены тарифа.
pub async fn reserve(
    tx: &mut Transaction<'_, Postgres>,
    buyer: Uuid,
    key: Uuid,
    version: Uuid,
    quoted: i32,
    current: u16,
) -> Result<Uuid, Error> {
    let existing: Option<(Uuid, Uuid, i32, String)> = sqlx::query_as(
        "SELECT id,version_id,bps,license FROM market.orders WHERE buyer=$1 AND client_key=$2",
    )
    .bind(buyer)
    .bind(key)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some((id, v, b, l)) = existing {
        return if (v, b, l.as_str()) == (version, quoted, LICENSE) {
            Ok(id)
        } else {
            Err(Error::Conflict)
        };
    }
    if quoted != i32::from(current) {
        return Err(Error::Conflict);
    }
    let fee = Rub::from_minor(PRICE, "RUB")
        .and_then(|price| price.fee(current))
        .map_err(|_| Error::Conflict)?;
    let id = Uuid::now_v7();
    let row=sqlx::query("INSERT INTO market.orders(id,buyer,client_key,version_id,sha256,title,seller,license,amount,currency,bps,fee)
 SELECT $1,$2,$3,v.id,v.sha256,p.title,p.owner_id,$5,$6,'RUB',$7,$8
 FROM market.versions v JOIN market.products p ON p.id=v.product_id JOIN people.accounts a ON a.id=p.owner_id
 WHERE v.id=$4 AND v.state='offered' AND v.delivery='entitled'
 AND NOT EXISTS (SELECT FROM market.antivirus_events e WHERE e.sha256=v.sha256 AND e.verdict='found'
 AND NOT EXISTS (SELECT FROM market.antivirus_reviews WHERE detection=e.event_id)) AND p.game='mta' AND p.owner_id<>$2
 AND a.status='active' AND a.email_verified_at IS NOT NULL FOR SHARE OF v,a
 ON CONFLICT(buyer,client_key) DO NOTHING")
.bind(id).bind(buyer).bind(key).bind(version).bind(LICENSE).bind(PRICE).bind(quoted).bind(fee.minor()).execute(&mut **tx).await?;
    if row.rows_affected() == 1 {
        return Ok(id);
    }
    sqlx::query_scalar("SELECT id FROM market.orders WHERE buyer=$1 AND client_key=$2 AND version_id=$3 AND bps=$4 AND license=$5")
.bind(buyer).bind(key).bind(version).bind(quoted).bind(LICENSE).fetch_optional(&mut **tx).await?.ok_or(Error::Conflict)
}
