use nexus_foundation::Pagination;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::identity::{Token, valid_email};

use super::{
    Error, Side, Thread, Ticket, attachments, insert_message, message_text, messages, save_reply,
    subject_text,
};

pub const PROOF_MINUTES: u32 = 30;
pub const SESSION_SECONDS: u32 = 7 * 24 * 60 * 60;

pub struct Mail {
    pub recipient: String,
    pub proof: Token,
}

pub async fn submit(
    tx: &mut Transaction<'_, Postgres>,
    recipient: &str,
    subject: &str,
    body: &str,
) -> Result<Mail, Error> {
    let recipient = address(recipient)?;
    let subject = subject_text(subject)?;
    let body = message_text(body)?;
    reserve_mail(tx, recipient).await?;
    let proof = Token::generate().map_err(Error::Token)?;
    sqlx::query("INSERT INTO ops.ticket_guest_access(id,recipient,pending_subject,pending_body,proof,proof_expires)
         VALUES($1,$2,$3,$4,$5,clock_timestamp()+make_interval(mins=>$6))")
        .bind(Uuid::now_v7()).bind(recipient).bind(subject).bind(body)
        .bind(proof.digest().as_slice()).bind(PROOF_MINUTES as i32)
        .execute(&mut **tx).await?;
    Ok(Mail {
        recipient: recipient.to_owned(),
        proof,
    })
}

pub async fn recover(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    address_input: &str,
) -> Result<Option<Mail>, Error> {
    let address_input = address(address_input)?;
    // Одинаковая квота до поиска и для неизвестного, и для существующего обращения.
    reserve_mail(tx, address_input).await?;
    let proof = Token::generate().map_err(Error::Token)?;
    let recipient = sqlx::query_scalar(
        "UPDATE ops.ticket_guest_access
        SET proof=$3,proof_expires=clock_timestamp()+make_interval(mins=>$4)
        WHERE id=$1 AND ticket_id IS NOT NULL AND lower(recipient)=$2 RETURNING recipient",
    )
    .bind(id)
    .bind(address_input.to_ascii_lowercase())
    .bind(proof.digest().as_slice())
    .bind(PROOF_MINUTES as i32)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(recipient.map(|recipient| Mail { recipient, proof }))
}

pub async fn confirm(
    tx: &mut Transaction<'_, Postgres>,
    proof: &Token,
) -> Result<(Uuid, Token), Error> {
    let row: (Uuid, Option<Uuid>, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT id,ticket_id,pending_subject,pending_body FROM ops.ticket_guest_access
        WHERE proof=$1 AND proof_expires>clock_timestamp() FOR UPDATE",
    )
    .bind(proof.digest().as_slice())
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::InvalidProof)?;
    let (id, ticket, subject, body) = row;
    if ticket.is_none() {
        let subject = subject.ok_or(Error::InvalidProof)?;
        let body = body.ok_or(Error::InvalidProof)?;
        sqlx::query("INSERT INTO ops.tickets(id,subject) VALUES($1,$2)")
            .bind(id)
            .bind(subject)
            .execute(&mut **tx)
            .await?;
        insert_message(tx, id, None, Side::Customer, &body).await?;
    }
    let session = Token::generate().map_err(Error::Token)?;
    sqlx::query("UPDATE ops.ticket_guest_access SET ticket_id=id,pending_subject=NULL,pending_body=NULL,
        proof=NULL,proof_expires=NULL,session_digest=$2,session_expires=clock_timestamp()+make_interval(secs=>$3)
        WHERE id=$1")
        .bind(id).bind(session.digest().as_slice()).bind(f64::from(SESSION_SECONDS))
        .execute(&mut **tx).await?;
    Ok((id, session))
}

pub(crate) async fn authorize(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    session: &Token,
) -> Result<(), Error> {
    sqlx::query_scalar::<_, Uuid>(
        "SELECT ticket_id FROM ops.ticket_guest_access
        WHERE ticket_id=$1 AND session_digest=$2 AND session_expires>clock_timestamp() FOR SHARE",
    )
    .bind(id)
    .bind(session.digest().as_slice())
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::Missing)?;
    Ok(())
}

pub async fn thread(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    session: &Token,
    page: Pagination,
) -> Result<Thread, Error> {
    authorize(tx, id, session).await?;
    let ticket = sqlx::query_as::<_, Ticket>(
        "SELECT t.id,t.subject,t.closed_at IS NOT NULL AS closed,
        EXISTS(SELECT FROM ops.support_agents WHERE account_id=t.assignee) AS assigned,
        false AS claimable,to_char(t.created_at AT TIME ZONE 'UTC','DD.MM.YYYY HH24:MI') AS date,
        (extract(epoch FROM t.created_at)*1000000)::bigint AS micros FROM ops.tickets t
        WHERE t.id=$1 AND t.requester IS NULL FOR SHARE",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::Missing)?;
    messages(tx, ticket, page).await
}

pub async fn ensure_reply(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    session: &Token,
) -> Result<(), Error> {
    authorize(tx, id, session).await?;
    let closed = sqlx::query_scalar::<_, bool>(
        "SELECT closed_at IS NOT NULL FROM ops.tickets WHERE id=$1 AND requester IS NULL FOR UPDATE")
        .bind(id).fetch_optional(&mut **tx).await?.ok_or(Error::Missing)?;
    if closed {
        return Err(Error::Closed);
    }
    Ok(())
}

pub async fn reply(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    session: &Token,
    body: &str,
    files: Vec<attachments::Upload>,
) -> Result<(), Error> {
    ensure_reply(tx, id, session).await?;
    save_reply(tx, id, None, Side::Customer, body, files).await
}

pub async fn download(
    tx: &mut Transaction<'_, Postgres>,
    ticket: Uuid,
    session: &Token,
    file: Uuid,
) -> Result<attachments::Download, Error> {
    authorize(tx, ticket, session).await?;
    attachments::load(tx, ticket, file).await
}

fn address(raw: &str) -> Result<&str, Error> {
    let recipient = raw.trim();
    if valid_email(recipient) {
        Ok(recipient)
    } else {
        Err(Error::Invalid("Укажите действительный адрес почты."))
    }
}

async fn reserve_mail(tx: &mut Transaction<'_, Postgres>, recipient: &str) -> Result<(), Error> {
    // Короткое окно общее для всех браузеров и процессов приложения.
    sqlx::query("SELECT pg_advisory_xact_lock(27061)")
        .execute(&mut **tx)
        .await?;
    sqlx::query("DELETE FROM ops.ticket_guest_attempts WHERE created_at<clock_timestamp()-interval '1 hour'")
        .execute(&mut **tx).await?;
    sqlx::query("DELETE FROM ops.ticket_guest_access WHERE ticket_id IS NULL AND proof_expires<=clock_timestamp()")
        .execute(&mut **tx).await?;
    let recipient = recipient.to_ascii_lowercase();
    let (global, per_address): (i64,i64) = sqlx::query_as("SELECT count(*),
        count(*) FILTER(WHERE address_digest=sha256(convert_to($1,'UTF8'))) FROM ops.ticket_guest_attempts")
        .bind(&recipient).fetch_one(&mut **tx).await?;
    if global >= 60 || per_address >= 3 {
        return Err(Error::Quota);
    }
    sqlx::query("INSERT INTO ops.ticket_guest_attempts(address_digest) VALUES(sha256(convert_to($1,'UTF8')))")
        .bind(recipient).execute(&mut **tx).await?;
    Ok(())
}
