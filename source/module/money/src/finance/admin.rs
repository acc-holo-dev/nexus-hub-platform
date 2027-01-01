use nexus_foundation::{Page, Pagination};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

#[derive(sqlx::FromRow)]
pub struct Payout {
    pub id: Uuid,
    pub order_id: Uuid,
    pub seller: String,
    pub amount: i64,
    pub title: String,
    pub state: String,
    pub date: String,
    pub micros: i64,
}

impl Payout {
    pub fn status(&self) -> &str {
        match self.state.as_str() {
            "pending" => "Ожидает сверки",
            "paid" => "Выплачено",
            "declined" => "Отклонено",
            "review" => "На проверке",
            _ => &self.state,
        }
    }
}

pub async fn payouts(
    tx: &mut Transaction<'_, Postgres>,
    page: Pagination,
) -> Result<Page<Payout>, sqlx::Error> {
    let (at, id, limit) = page.bounds();
    let rows = sqlx::query_as::<_, Payout>(
        "SELECT p.id,p.order_id,p.amount,p.state,o.title,u.key AS seller,
        to_char(p.expires_at AT TIME ZONE 'UTC','DD.MM.YYYY HH24:MI') AS date,
        (extract(epoch FROM p.expires_at)*1000000)::bigint AS micros
        FROM money.payouts p JOIN market.orders o ON o.id=p.order_id
        JOIN people.usernames u ON u.account_id=p.seller AND u.kind='current'
        WHERE p.state<>'quote' AND ($1::bigint IS NULL OR (p.expires_at,p.id)<
          (TIMESTAMPTZ 'epoch'+$1::bigint*interval '1 microsecond',$2::uuid))
        ORDER BY p.expires_at DESC,p.id DESC LIMIT $3",
    )
    .bind(at)
    .bind(id)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await?;
    Ok(Page::from_rows(rows, |entry| {
        let (at, id) = (entry.micros, entry.id);
        (entry, at, id)
    }))
}
