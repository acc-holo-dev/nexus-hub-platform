use nexus_foundation::{Page, Pagination};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::{
    identity::Token,
    support::{self, guest},
};

pub mod email;
pub mod preferences;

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
    // Для гостя получатель определяется только подтверждённым обращением.
    sqlx::query(
        "INSERT INTO ops.notifications(id,recipient,ticket_id,entry_id,kind)
        SELECT $1,t.requester,t.id,$3,$4 FROM ops.tickets t
        LEFT JOIN ops.notification_preferences p
          ON p.account_id=t.requester AND p.category=$4 AND p.channel='in_app'
        WHERE t.id=$2 AND (
            (t.requester IS NOT NULL AND COALESCE(p.enabled, true))
            OR (t.requester IS NULL AND EXISTS (SELECT FROM ops.ticket_guest_access g WHERE g.ticket_id=t.id))
        )",
    )
    .bind(Uuid::now_v7())
    .bind(ticket)
    .bind(entry)
    .bind(kind)
    .execute(&mut **tx)
    .await?;
    email::enqueue(tx, ticket, kind, entry.unwrap_or(ticket)).await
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

pub struct Feed {
    pub page: Page<Notice>,
    pub unread: i64,
}

#[derive(Clone, Copy)]
enum Audience {
    Account(Uuid),
    GuestTicket(Uuid),
}

impl Audience {
    fn filter(self) -> (&'static str, Uuid) {
        match self {
            Self::Account(recipient) => ("n.recipient=$1", recipient),
            Self::GuestTicket(ticket) => ("n.ticket_id=$1 AND n.recipient IS NULL", ticket),
        }
    }
}

pub async fn for_account(
    tx: &mut Transaction<'_, Postgres>,
    recipient: Uuid,
    page: Pagination,
) -> Result<Feed, sqlx::Error> {
    list(tx, Audience::Account(recipient), page).await
}

pub async fn for_guest(
    tx: &mut Transaction<'_, Postgres>,
    ticket: Uuid,
    session: &Token,
    page: Pagination,
) -> Result<Feed, support::Error> {
    guest::authorize(tx, ticket, session).await?;
    Ok(list(tx, Audience::GuestTicket(ticket), page).await?)
}

pub async fn revision_for_account(
    tx: &mut Transaction<'_, Postgres>,
    recipient: Uuid,
) -> Result<(i64, i64), sqlx::Error> {
    revision(tx, Audience::Account(recipient)).await
}

pub async fn revision_for_guest(
    tx: &mut Transaction<'_, Postgres>,
    ticket: Uuid,
    session: &Token,
) -> Result<(i64, i64), support::Error> {
    guest::authorize(tx, ticket, session).await?;
    Ok(revision(tx, Audience::GuestTicket(ticket)).await?)
}

async fn revision(
    tx: &mut Transaction<'_, Postgres>,
    audience: Audience,
) -> Result<(i64, i64), sqlx::Error> {
    let (filter, scope) = audience.filter();
    // В этой ленте события добавляются, а отметка чтения движется только вперёд.
    sqlx::query_as(&format!(
        "SELECT count(*),count(*) FILTER(WHERE n.read_at IS NULL)
        FROM ops.notifications n JOIN ops.tickets t ON t.id=n.ticket_id
          AND t.requester IS NOT DISTINCT FROM n.recipient WHERE {filter}"
    ))
    .bind(scope)
    .fetch_one(&mut **tx)
    .await
}

async fn list(
    tx: &mut Transaction<'_, Postgres>,
    audience: Audience,
    page: Pagination,
) -> Result<Feed, sqlx::Error> {
    let (filter, scope) = audience.filter();
    let (at, id, limit) = page.bounds();
    let rows = sqlx::query_as::<_, Notice>(&format!(
        "SELECT n.id,n.ticket_id,t.subject,
        n.kind='support_reply' AS reply,n.read_at IS NULL AS unread,
        to_char(n.created_at AT TIME ZONE 'UTC','DD.MM.YYYY HH24:MI') AS date,
        (extract(epoch FROM n.created_at)*1000000)::bigint AS micros
        FROM ops.notifications n JOIN ops.tickets t ON t.id=n.ticket_id
          AND t.requester IS NOT DISTINCT FROM n.recipient
        WHERE {filter} AND ($2::bigint IS NULL OR (n.created_at,n.id)<
          (TIMESTAMPTZ 'epoch'+$2::bigint*interval '1 microsecond',$3::uuid))
        ORDER BY n.created_at DESC,n.id DESC LIMIT $4"
    ))
    .bind(scope)
    .bind(at)
    .bind(id)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await?;
    let unread = sqlx::query_scalar(&format!(
        "SELECT count(*) FROM ops.notifications n
        JOIN ops.tickets t ON t.id=n.ticket_id AND t.requester IS NOT DISTINCT FROM n.recipient
        WHERE {filter} AND n.read_at IS NULL"
    ))
    .bind(scope)
    .fetch_one(&mut **tx)
    .await?;
    let page = Page::from_rows(rows, |entry| {
        let (at, id) = (entry.micros, entry.id);
        (entry, at, id)
    });
    Ok(Feed { page, unread })
}

pub async fn mark_read(
    tx: &mut Transaction<'_, Postgres>,
    recipient: Uuid,
    id: Uuid,
) -> Result<bool, sqlx::Error> {
    mark(tx, Audience::Account(recipient), id).await
}

pub async fn mark_guest_read(
    tx: &mut Transaction<'_, Postgres>,
    ticket: Uuid,
    session: &Token,
    id: Uuid,
) -> Result<bool, support::Error> {
    guest::authorize(tx, ticket, session).await?;
    Ok(mark(tx, Audience::GuestTicket(ticket), id).await?)
}

async fn mark(
    tx: &mut Transaction<'_, Postgres>,
    audience: Audience,
    id: Uuid,
) -> Result<bool, sqlx::Error> {
    let (filter, scope) = audience.filter();
    Ok(sqlx::query(&format!(
        "UPDATE ops.notifications n SET read_at=coalesce(n.read_at,clock_timestamp())
        FROM ops.tickets t WHERE n.id=$2 AND {filter}
          AND t.id=n.ticket_id AND t.requester IS NOT DISTINCT FROM n.recipient"
    ))
    .bind(scope)
    .bind(id)
    .execute(&mut **tx)
    .await?
    .rows_affected()
        == 1)
}
