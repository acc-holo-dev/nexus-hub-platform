use crate::resources::{Archive, Error};
use sqlx::PgPool;
use uuid::Uuid;

// Замена снимает версию с витрины, но не аннулирует приобретённое право.
const ACCESS:&str=" FROM market.orders o JOIN market.entitlements e ON e.order_id=o.id
 JOIN market.versions v ON v.id=o.version_id AND v.sha256=o.sha256
 WHERE o.buyer=$1 AND e.revoked_at IS NULL AND v.delivery='entitled'
 AND (v.state='offered' OR (v.state='revoked' AND EXISTS
 (SELECT FROM market.publication_events p WHERE p.version_id=v.id AND p.action='replaced')
 AND NOT EXISTS (SELECT FROM market.publication_events p WHERE p.version_id=v.id AND p.action='revoked')))
 AND NOT EXISTS (SELECT FROM market.antivirus_events a WHERE a.sha256=o.sha256 AND a.verdict='found'
 AND NOT EXISTS (SELECT FROM market.antivirus_reviews WHERE detection=a.event_id))";

pub async fn download(pool: &PgPool, buyer: Uuid, version: Uuid) -> Result<Archive, Error> {
    sqlx::query_as(&format!(
        "SELECT v.id,v.size_bytes,o.sha256 {ACCESS} AND v.id=$2 LIMIT 1"
    ))
    .bind(buyer)
    .bind(version)
    .fetch_optional(pool)
    .await?
    .ok_or(Error::NotFound)
}

pub async fn library(pool: &PgPool, buyer: Uuid) -> Result<Vec<(Uuid, String, String)>, Error> {
    Ok(sqlx::query_as(&format!(
        "SELECT DISTINCT v.id,o.title,encode(o.sha256,'hex') {ACCESS} ORDER BY v.id DESC"
    ))
    .bind(buyer)
    .fetch_all(pool)
    .await?)
}
