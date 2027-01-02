use nexus_foundation::{Page, Pagination};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

pub(crate) enum SupportEvent {
    Reply(Uuid),
    Closed,
}

pub(crate) async fn record(
    tx: &mut Transaction<'_, Postgres>,
    ticket: Uuid,
    event: SupportEvent,
) -> Result<(), sqlx::Error> {
    let (kind, entry) = match event {
        SupportEvent::Reply(entry) => ("support_reply", Some(entry)),
        SupportEvent::Closed => ("support_closed", None),
    };
    // У гостевого обращения нет получателя в кабинете.
    sqlx::query(
        "INSERT INTO ops.notifications(id,recipient,ticket_id,entry_id,kind)
        SELECT $1,requester,id,$3,$4 FROM ops.tickets WHERE id=$2 AND requester IS NOT NULL",
    )
    .bind(Uuid::now_v7())
    .bind(ticket)
    .bind(entry)
    .bind(kind)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[derive(sqlx::FromRow)]
pub struct Notice {
    pub id: Uuid,
    pub ticket_id: Uuid,
    pub subject: String,
    pub reply: bool,
    pub unread: bool,
    pub date: String,
    micros: i64,
}

pub async fn list(
    tx: &mut Transaction<'_, Postgres>,
    recipient: Uuid,
    page: Pagination,
) -> Result<Page<Notice>, sqlx::Error> {
    let (at, id, limit) = page.bounds();
    let rows = sqlx::query_as::<_, Notice>(
        "SELECT n.id,n.ticket_id,t.subject,
        n.kind='support_reply' AS reply,n.read_at IS NULL AS unread,
        to_char(n.created_at AT TIME ZONE 'UTC','DD.MM.YYYY HH24:MI') AS date,
        (extract(epoch FROM n.created_at)*1000000)::bigint AS micros
        FROM ops.notifications n JOIN ops.tickets t ON t.id=n.ticket_id AND t.requester=n.recipient
        WHERE n.recipient=$1 AND ($2::bigint IS NULL OR (n.created_at,n.id)<
          (TIMESTAMPTZ 'epoch'+$2::bigint*interval '1 microsecond',$3::uuid))
        ORDER BY n.created_at DESC,n.id DESC LIMIT $4",
    )
    .bind(recipient)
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

pub async fn unread(
    tx: &mut Transaction<'_, Postgres>,
    recipient: Uuid,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT count(*) FROM ops.notifications n
        JOIN ops.tickets t ON t.id=n.ticket_id AND t.requester=n.recipient
        WHERE n.recipient=$1 AND n.read_at IS NULL",
    )
    .bind(recipient)
    .fetch_one(&mut **tx)
    .await
}

pub async fn mark_read(
    tx: &mut Transaction<'_, Postgres>,
    recipient: Uuid,
    id: Uuid,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query("UPDATE ops.notifications n SET read_at=coalesce(n.read_at,clock_timestamp())
        FROM ops.tickets t WHERE n.id=$2 AND n.recipient=$1 AND t.id=n.ticket_id AND t.requester=n.recipient")
        .bind(recipient).bind(id).execute(&mut **tx).await?.rows_affected()==1)
}
