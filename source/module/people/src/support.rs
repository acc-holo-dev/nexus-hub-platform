//! P27. Закрытая переписка автора и назначенного сотрудника.
use nexus_foundation::{Page, Pagination};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

pub mod attachments;
pub mod guest;

#[derive(Clone, Copy)]
pub enum Side {
    Customer,
    Staff,
}

impl Side {
    fn staff(self) -> bool {
        matches!(self, Self::Staff)
    }
}

#[derive(Debug)]
pub enum Error {
    Missing,
    InvalidProof,
    Token(crate::identity::IdentityError),
    Closed,
    Quota,
    AttachmentQuota,
    Invalid(&'static str),
    Database(sqlx::Error),
}

impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

#[derive(sqlx::FromRow)]
pub struct Ticket {
    pub id: Uuid,
    pub subject: Option<String>,
    pub closed: bool,
    pub assigned: bool,
    pub claimable: bool,
    pub date: String,
    micros: i64,
}

#[derive(sqlx::FromRow)]
pub struct Message {
    id: Uuid,
    pub staff: bool,
    pub body: String,
    #[sqlx(skip)]
    pub attachments: Vec<attachments::Attachment>,
    pub date: String,
    micros: i64,
}

pub struct Thread {
    pub ticket: Ticket,
    pub messages: Page<Message>,
}

// Прежний сотрудник теряет доступ сразу после отзыва роли.
// В очереди доступны метаданные заявки, но не её тема или содержимое.
const AVAILABLE: &str = "(t.assignee IS NULL OR NOT EXISTS(
    SELECT FROM ops.support_agents a WHERE a.account_id=t.assignee))";

async fn check_side(
    tx: &mut Transaction<'_, Postgres>,
    actor: Uuid,
    side: Side,
) -> Result<(), Error> {
    if side.staff() && !crate::admin::lock_support(tx, actor).await? {
        return Err(Error::Missing);
    }
    Ok(())
}

pub async fn list(
    tx: &mut Transaction<'_, Postgres>,
    actor: Uuid,
    side: Side,
    page: Pagination,
) -> Result<Page<Ticket>, Error> {
    check_side(tx, actor, side).await?;
    let (at, id, limit) = page.bounds();
    let rows = sqlx::query_as::<_, Ticket>(&format!("SELECT t.id,
        CASE WHEN NOT $2 OR t.assignee=$1 THEN t.subject END AS subject,
        t.closed_at IS NOT NULL AS closed, t.assignee IS NOT NULL AND NOT {AVAILABLE} AS assigned,
        $2 AND t.assignee IS DISTINCT FROM $1 AND {AVAILABLE} AS claimable,
        to_char(t.created_at AT TIME ZONE 'UTC','DD.MM.YYYY HH24:MI') AS date,
        (extract(epoch FROM t.created_at)*1000000)::bigint AS micros
        FROM ops.tickets t
        WHERE (NOT $2 AND t.requester=$1 OR $2 AND t.requester IS DISTINCT FROM $1 AND
            (t.assignee=$1 OR t.closed_at IS NULL AND {AVAILABLE}))
          AND ($3::bigint IS NULL OR (t.created_at,t.id)<(TIMESTAMPTZ 'epoch'+$3::bigint*interval '1 microsecond',$4::uuid))
        ORDER BY t.created_at DESC,t.id DESC LIMIT $5"))
        .bind(actor).bind(side.staff()).bind(at).bind(id).bind(limit).fetch_all(&mut **tx).await?;
    Ok(Page::from_rows(rows, |entry| {
        let key = (entry.micros, entry.id);
        (entry, key.0, key.1)
    }))
}

pub async fn thread(
    tx: &mut Transaction<'_, Postgres>,
    actor: Uuid,
    side: Side,
    id: Uuid,
    page: Pagination,
) -> Result<Thread, Error> {
    check_side(tx, actor, side).await?;
    let ticket = sqlx::query_as::<_, Ticket>(
        "SELECT t.id,t.subject,t.closed_at IS NOT NULL AS closed,
        EXISTS(SELECT FROM ops.support_agents WHERE account_id=t.assignee) AS assigned,
        false AS claimable,to_char(t.created_at AT TIME ZONE 'UTC','DD.MM.YYYY HH24:MI') AS date,
        (extract(epoch FROM t.created_at)*1000000)::bigint AS micros
        FROM ops.tickets t WHERE t.id=$1 AND
          (NOT $3 AND t.requester=$2 OR $3 AND t.assignee=$2 AND t.requester IS DISTINCT FROM $2)
        FOR SHARE OF t",
    )
    .bind(id)
    .bind(actor)
    .bind(side.staff())
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::Missing)?;
    messages(tx, ticket, page).await
}

async fn messages(
    tx: &mut Transaction<'_, Postgres>,
    ticket: Ticket,
    page: Pagination,
) -> Result<Thread, Error> {
    let id = ticket.id;
    let (at, key, limit) = page.bounds();
    let rows = sqlx::query_as::<_, Message>(
        "SELECT id,staff,body,to_char(created_at AT TIME ZONE 'UTC','DD.MM.YYYY HH24:MI') AS date,
         (extract(epoch FROM created_at)*1000000)::bigint AS micros FROM ops.ticket_entries
         WHERE ticket_id=$1 AND ($2::bigint IS NULL OR (created_at,id)<
            (TIMESTAMPTZ 'epoch'+$2::bigint*interval '1 microsecond',$3::uuid))
         ORDER BY created_at DESC,id DESC LIMIT $4",
    )
    .bind(id)
    .bind(at)
    .bind(key)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await?;
    let mut messages = Page::from_rows(rows, |entry| {
        let key = (entry.micros, entry.id);
        (entry, key.0, key.1)
    });
    attachments::collect(tx, &mut messages.items).await?;
    messages.items.reverse();
    Ok(Thread { ticket, messages })
}

pub async fn create(
    tx: &mut Transaction<'_, Postgres>,
    actor: Uuid,
    subject: &str,
    body: &str,
) -> Result<Uuid, Error> {
    let subject = subject_text(subject)?;
    let body = message_text(body)?;
    // Один лимит на аккаунт независимо от числа его активных сеансов.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::uuid::text,27059))")
        .bind(actor)
        .execute(&mut **tx)
        .await?;
    let recent: i64 = sqlx::query_scalar("SELECT count(*) FROM ops.tickets WHERE requester=$1 AND created_at>=now()-interval '1 hour'")
        .bind(actor).fetch_one(&mut **tx).await?;
    if recent >= 10 {
        return Err(Error::Quota);
    }
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO ops.tickets(id,requester,subject) VALUES($1,$2,$3)")
        .bind(id)
        .bind(actor)
        .bind(subject)
        .execute(&mut **tx)
        .await?;
    insert_message(tx, id, Some(actor), Side::Customer, &body).await?;
    Ok(id)
}

pub async fn claim(tx: &mut Transaction<'_, Postgres>, actor: Uuid, id: Uuid) -> Result<(), Error> {
    check_side(tx, actor, Side::Staff).await?;
    let row: (Option<Uuid>, bool) = sqlx::query_as(
        "SELECT assignee,closed_at IS NOT NULL FROM ops.tickets
        WHERE id=$1 AND requester IS DISTINCT FROM $2 FOR UPDATE",
    )
    .bind(id)
    .bind(actor)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::Missing)?;
    if row.1 {
        return Err(Error::Missing);
    }
    if row.0 == Some(actor) {
        return Ok(());
    }
    if let Some(previous) = row.0
        && crate::admin::lock_support(tx, previous).await?
    {
        return Err(Error::Missing);
    }
    sqlx::query("UPDATE ops.tickets SET assignee=$2 WHERE id=$1")
        .bind(id)
        .bind(actor)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn lock_ticket(
    tx: &mut Transaction<'_, Postgres>,
    actor: Uuid,
    side: Side,
    id: Uuid,
) -> Result<bool, Error> {
    check_side(tx, actor, side).await?;
    sqlx::query_scalar(
        "SELECT closed_at IS NOT NULL FROM ops.tickets WHERE id=$1 AND
        (NOT $3 AND requester=$2 OR $3 AND assignee=$2 AND requester IS DISTINCT FROM $2) FOR UPDATE",
    )
    .bind(id)
    .bind(actor)
    .bind(side.staff())
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::Missing)
}

pub async fn ensure_reply(
    tx: &mut Transaction<'_, Postgres>,
    actor: Uuid,
    side: Side,
    id: Uuid,
) -> Result<(), Error> {
    if lock_ticket(tx, actor, side, id).await? {
        return Err(Error::Closed);
    }
    Ok(())
}

pub async fn reply(
    tx: &mut Transaction<'_, Postgres>,
    actor: Uuid,
    side: Side,
    id: Uuid,
    body: &str,
    files: Vec<attachments::Upload>,
) -> Result<(), Error> {
    ensure_reply(tx, actor, side, id).await?;
    save_reply(tx, id, Some(actor), side, body, files).await
}

pub async fn download(
    tx: &mut Transaction<'_, Postgres>,
    actor: Uuid,
    side: Side,
    ticket: Uuid,
    file: Uuid,
) -> Result<attachments::Download, Error> {
    lock_ticket(tx, actor, side, ticket).await?;
    attachments::load(tx, ticket, file).await
}

async fn save_reply(
    tx: &mut Transaction<'_, Postgres>,
    ticket: Uuid,
    actor: Option<Uuid>,
    side: Side,
    body: &str,
    files: Vec<attachments::Upload>,
) -> Result<(), Error> {
    let entry = insert_message(tx, ticket, actor, side, &message_text(body)?).await?;
    attachments::insert(tx, ticket, entry, files).await?;
    if side.staff() {
        crate::notifications::record(tx, ticket, crate::notifications::SupportEvent::Reply(entry))
            .await?;
    }
    Ok(())
}

pub async fn close(tx: &mut Transaction<'_, Postgres>, actor: Uuid, id: Uuid) -> Result<(), Error> {
    if !lock_ticket(tx, actor, Side::Staff, id).await? {
        sqlx::query("UPDATE ops.tickets SET closed_at=clock_timestamp() WHERE id=$1")
            .bind(id)
            .execute(&mut **tx)
            .await?;
        crate::notifications::record(tx, id, crate::notifications::SupportEvent::Closed).await?;
    }
    Ok(())
}

fn subject_text(subject: &str) -> Result<&str, Error> {
    let subject = subject.trim();
    if !(3..=120).contains(&subject.chars().count()) || subject.chars().any(char::is_control) {
        return Err(Error::Invalid(
            "Тема должна содержать от 3 до 120 символов в одной строке.",
        ));
    }
    Ok(subject)
}

fn message_text(raw: &str) -> Result<String, Error> {
    let body = raw.replace("\r\n", "\n");
    let body = body.trim();
    if !(1..=4000).contains(&body.chars().count())
        || body
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return Err(Error::Invalid(
            "Сообщение должно содержать от 1 до 4000 символов.",
        ));
    }
    Ok(body.to_owned())
}

async fn insert_message(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    actor: Option<Uuid>,
    side: Side,
    body: &str,
) -> Result<Uuid, Error> {
    let entry = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO ops.ticket_entries(id,ticket_id,author,staff,body) VALUES($1,$2,$3,$4,$5)",
    )
    .bind(entry)
    .bind(id)
    .bind(actor)
    .bind(side.staff())
    .bind(body)
    .execute(&mut **tx)
    .await?;
    Ok(entry)
}
