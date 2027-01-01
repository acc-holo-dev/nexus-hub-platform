//! Только проекции покупателя. Ни один запрос не меняет расчёты или права.
use super::entitlements::RIGHT;
use crate::resources::Error;
use nexus_foundation::{Page, Pagination};
use sqlx::PgPool;
use uuid::Uuid;

#[derive(sqlx::FromRow)]
pub struct LibraryItem {
    pub id: Uuid,
    pub order_id: Uuid,
    pub product_id: Uuid,
    pub title: String,
    pub hash: String,
    pub label: String,
    pub size: String,
    pub date: String,
    pub current: bool,
    pub update: Option<Uuid>,
    pub update_label: String,
    pub update_owned: bool,
    pub update_free: bool,
    pub micros: i64,
}

pub async fn library(
    pool: &PgPool,
    buyer: Uuid,
    page: Pagination,
) -> Result<Page<LibraryItem>, Error> {
    let (at, id, limit) = page.bounds();
    // Стабильный курсор принадлежит версии, а не дубликату покупки.
    let rows=sqlx::query_as::<_,LibraryItem>(&format!("WITH eligible AS (
      SELECT DISTINCT ON(v.id) v.id,o.id AS order_id,o.title,encode(o.sha256,'hex') AS hash,
        coalesce(n.label,'') AS label,round(v.size_bytes::numeric/1024,1)::text AS size,
        to_char(o.accepted_at AT TIME ZONE 'UTC','DD.MM.YYYY') AS date,
        v.state='offered' AS current,v.product_id,v.created_at,
        (extract(epoch FROM v.created_at)*1000000)::bigint AS micros
      FROM market.orders o JOIN market.entitlements e ON e.order_id=o.id
        JOIN market.versions v ON v.id=o.version_id LEFT JOIN market.version_notes n ON n.version_id=v.id
      WHERE o.buyer=$1 AND ({RIGHT}) ORDER BY v.id,o.accepted_at DESC,o.id DESC
    ), page AS (
      SELECT * FROM eligible WHERE ($2::bigint IS NULL OR (created_at,id) <
          (TIMESTAMPTZ 'epoch'+$2::bigint*interval '1 microsecond',$3::uuid))
      ORDER BY created_at DESC,id DESC LIMIT $4
    )
    SELECT page.*,new.id AS update,coalesce(nn.label,'') AS update_label,
      EXISTS(SELECT FROM eligible x WHERE x.id=new.id) AS update_owned,coalesce(new.delivery='free',false) AS update_free
    FROM page LEFT JOIN LATERAL (
      SELECT v.id,v.delivery FROM market.versions v JOIN market.products p ON p.id=v.product_id
        JOIN people.accounts a ON a.id=p.owner_id
      WHERE v.product_id=page.product_id AND v.id<>page.id AND (({}) OR
        (v.state='published' AND v.delivery='free' AND p.game='mta'
        AND NOT EXISTS (SELECT FROM market.antivirus_events e WHERE e.sha256=v.sha256 AND e.verdict='found'
          AND NOT EXISTS (SELECT FROM market.antivirus_reviews WHERE detection=e.event_id)))) LIMIT 1
    ) new ON true LEFT JOIN market.version_notes nn ON nn.version_id=new.id
    ORDER BY page.created_at DESC,page.id DESC",super::OFFER_RULE))
      .bind(buyer).bind(at).bind(id).bind(limit).fetch_all(pool).await?;
    Ok(Page::from_rows(rows, |r| {
        let (at, id) = (r.micros, r.id);
        (r, at, id)
    }))
}

#[derive(sqlx::FromRow)]
pub struct BuyerStats {
    pub orders: i64,
    pub available: i64,
    pub paid: i64,
    pub refunded: i64,
    pub open_cases: i64,
}

pub async fn stats(pool: &PgPool, buyer: Uuid) -> Result<BuyerStats, Error> {
    Ok(sqlx::query_as(&format!("SELECT count(*) AS orders,
      coalesce(sum(o.amount) FILTER(WHERE s.order_id IS NOT NULL),0)::bigint AS paid,
      coalesce(sum(t.paid),0)::bigint AS refunded,
      count(DISTINCT v.id) FILTER(WHERE ({RIGHT})) AS available,
      (SELECT count(*) FROM market.refunds f JOIN market.orders x ON x.id=f.order_id
         WHERE x.buyer=$1 AND f.state NOT IN ('paid','rejected')) AS open_cases
      FROM market.orders o JOIN market.versions v ON v.id=o.version_id
      LEFT JOIN market.settlements s ON s.order_id=o.id LEFT JOIN market.entitlements e ON e.order_id=o.id
      LEFT JOIN market.refund_totals t ON t.order_id=o.id WHERE o.buyer=$1"))
        .bind(buyer).fetch_one(pool).await?)
}

#[derive(sqlx::FromRow)]
pub struct BuyerOrder {
    pub id: Uuid,
    pub version_id: Uuid,
    pub title: String,
    pub label: String,
    pub license: String,
    pub hash: String,
    pub amount: i64,
    pub fee: i64,
    pub date: String,
    pub state: String,
    pub receipt: Option<Uuid>,
    pub settled: bool,
    pub granted: bool,
    pub revoked: bool,
    pub available: bool,
    pub refunded: i64,
    pub remaining: i64,
    pub open_cases: i64,
    pub micros: i64,
}

impl BuyerOrder {
    pub fn short_id(&self) -> String {
        let id = self.id.simple().to_string();
        id[id.len() - 8..].to_owned()
    }
    pub fn status(&self) -> &str {
        match self.state.as_str() {
            "paid" => "платёж подтверждён",
            "declined" => "платёж отклонён",
            "processing" => "подтверждение обрабатывается",
            "review" => "требуется сверка",
            _ => "Ответ не получен",
        }
    }
    pub fn access(&self) -> &str {
        if self.available {
            "Доступен"
        } else if self.revoked {
            "Право отозвано"
        } else if self.granted {
            "Выдача заблокирована"
        } else {
            "Право не выдано"
        }
    }
    pub fn can_claim(&self) -> bool {
        self.settled && self.remaining > 0
    }
}

fn order_select() -> String {
    format!("SELECT o.id,o.version_id,o.title,coalesce(n.label,'') AS label,o.license,encode(o.sha256,'hex') AS hash,
      o.amount,o.fee,to_char(o.accepted_at AT TIME ZONE 'UTC','DD.MM.YYYY HH24:MI') AS date,
      CASE WHEN s.order_id IS NOT NULL THEN CASE WHEN r.confirmed AND r.id=s.receipt THEN 'paid' ELSE 'review' END
           WHEN r.confirmed THEN 'processing' WHEN r.id IS NOT NULL THEN 'declined' ELSE 'unknown' END AS state,
      r.id AS receipt,s.order_id IS NOT NULL AS settled,e.order_id IS NOT NULL AS granted,
      e.revoked_at IS NOT NULL AS revoked,coalesce(({RIGHT}),false) AS available,
      coalesce(t.paid,0) AS refunded,greatest(o.amount-coalesce(t.reserved,0),0) AS remaining,
      (SELECT count(*) FROM market.refunds f WHERE f.order_id=o.id AND f.state NOT IN ('paid','rejected')) AS open_cases,
      (extract(epoch FROM o.accepted_at)*1000000)::bigint AS micros
      FROM market.orders o JOIN market.versions v ON v.id=o.version_id
      LEFT JOIN market.version_notes n ON n.version_id=v.id
      LEFT JOIN market.settlements s ON s.order_id=o.id LEFT JOIN market.entitlements e ON e.order_id=o.id
      LEFT JOIN market.refund_totals t ON t.order_id=o.id
      LEFT JOIN mock.receipts r ON r.order_key=o.id AND r.amount=o.amount AND r.currency=o.currency")
}

pub async fn orders(
    pool: &PgPool,
    buyer: Uuid,
    page: Pagination,
) -> Result<Page<BuyerOrder>, Error> {
    let (at, id, limit) = page.bounds();
    let rows=sqlx::query_as::<_,BuyerOrder>(&format!("{} WHERE o.buyer=$1 AND ($2::bigint IS NULL OR (o.accepted_at,o.id) <
      (TIMESTAMPTZ 'epoch'+$2::bigint*interval '1 microsecond',$3::uuid)) ORDER BY o.accepted_at DESC,o.id DESC LIMIT $4",order_select()))
      .bind(buyer).bind(at).bind(id).bind(limit).fetch_all(pool).await?;
    Ok(Page::from_rows(rows, |r| {
        let (at, id) = (r.micros, r.id);
        (r, at, id)
    }))
}

pub async fn order(pool: &PgPool, buyer: Uuid, id: Uuid) -> Result<BuyerOrder, Error> {
    sqlx::query_as(&format!("{} WHERE o.buyer=$1 AND o.id=$2", order_select()))
        .bind(buyer)
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or(Error::NotFound)
}

#[derive(sqlx::FromRow)]
pub struct Refund {
    pub id: Uuid,
    pub amount: i64,
    pub state: String,
    pub reason: String,
    pub date: String,
    pub micros: i64,
}
impl Refund {
    pub fn status(&self) -> &str {
        match self.state.as_str() {
            "paid" => "возвращено",
            "rejected" => "отказ",
            "bank" => "банковский спор",
            "unknown" => "ожидается подтверждение",
            "review" => "требуется сверка",
            _ => "на рассмотрении",
        }
    }
}
pub async fn refunds(
    pool: &PgPool,
    buyer: Uuid,
    order: Uuid,
    page: Pagination,
) -> Result<Page<Refund>, Error> {
    let (at, id, limit) = page.bounds();
    let rows=sqlx::query_as::<_,Refund>("SELECT f.id,f.amount,f.state,f.reason,to_char(f.created_at AT TIME ZONE 'UTC','DD.MM.YYYY HH24:MI') AS date,
      (extract(epoch FROM f.created_at)*1000000)::bigint AS micros FROM market.refunds f JOIN market.orders o ON o.id=f.order_id
      WHERE o.buyer=$1 AND o.id=$2 AND ($3::bigint IS NULL OR (f.created_at,f.id)<(TIMESTAMPTZ 'epoch'+$3::bigint*interval '1 microsecond',$4::uuid))
      ORDER BY f.created_at DESC,f.id DESC LIMIT $5")
      .bind(buyer).bind(order).bind(at).bind(id).bind(limit).fetch_all(pool).await?;
    Ok(Page::from_rows(rows, |r| {
        let (at, id) = (r.micros, r.id);
        (r, at, id)
    }))
}
