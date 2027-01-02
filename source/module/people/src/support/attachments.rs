use std::collections::HashMap;

use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::{Error, Message};

pub const FILES_PER_REPLY: usize = 3;
pub const MAX_FILE: usize = 1024 * 1024;
const FILES_PER_TICKET: i64 = 20;
const BYTES_PER_TICKET: i64 = 10 * 1024 * 1024;

pub struct Upload {
    pub name: String,
    pub kind: &'static str,
    pub content: Vec<u8>,
}

#[derive(sqlx::FromRow)]
pub struct Attachment {
    pub id: Uuid,
    pub file_name: String,
    pub bytes: i32,
}

#[derive(sqlx::FromRow)]
pub struct Download {
    pub file_name: String,
    pub kind: String,
    pub content: Vec<u8>,
}

pub(super) async fn insert(
    tx: &mut Transaction<'_, Postgres>,
    ticket: Uuid,
    entry: Uuid,
    files: Vec<Upload>,
) -> Result<(), Error> {
    if files.is_empty() {
        return Ok(());
    }
    if files.len() > FILES_PER_REPLY || files.iter().any(|file| file.content.len() > MAX_FILE) {
        return Err(Error::AttachmentQuota);
    }
    // Строка обращения уже заблокирована: параллельные ответы считают квоту последовательно.
    let (count, bytes): (i64,i64) = sqlx::query_as("SELECT count(*),coalesce(sum(octet_length(a.content)),0)
        FROM ops.ticket_attachments a JOIN ops.ticket_entries e ON e.id=a.ticket_entry_id WHERE e.ticket_id=$1")
        .bind(ticket).fetch_one(&mut **tx).await?;
    let uploaded = files
        .iter()
        .map(|file| file.content.len() as i64)
        .sum::<i64>();
    if count + files.len() as i64 > FILES_PER_TICKET || bytes + uploaded > BYTES_PER_TICKET {
        return Err(Error::AttachmentQuota);
    }
    for (index, file) in files.into_iter().enumerate() {
        sqlx::query(
            "INSERT INTO ops.ticket_attachments(id,ticket_entry_id,position,file_name,kind,content)
            VALUES($1,$2,$3,$4,$5,$6)",
        )
        .bind(Uuid::now_v7())
        .bind(entry)
        .bind(index as i16 + 1)
        .bind(file.name)
        .bind(file.kind)
        .bind(file.content)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

pub(super) async fn collect(
    tx: &mut Transaction<'_, Postgres>,
    messages: &mut [Message],
) -> Result<(), Error> {
    if messages.is_empty() {
        return Ok(());
    }
    let ids = messages.iter().map(|item| item.id).collect::<Vec<_>>();
    let rows: Vec<(Uuid, Uuid, String, i32)> = sqlx::query_as(
        "SELECT ticket_entry_id,id,file_name,octet_length(content) FROM ops.ticket_attachments
         WHERE ticket_entry_id=ANY($1) ORDER BY ticket_entry_id,position",
    )
    .bind(&ids)
    .fetch_all(&mut **tx)
    .await?;
    let mut groups: HashMap<Uuid, Vec<Attachment>> = HashMap::new();
    for (entry, id, file_name, bytes) in rows {
        groups.entry(entry).or_default().push(Attachment {
            id,
            file_name,
            bytes,
        });
    }
    for message in messages {
        message.attachments = groups.remove(&message.id).unwrap_or_default();
    }
    Ok(())
}

pub(super) async fn load(
    tx: &mut Transaction<'_, Postgres>,
    ticket: Uuid,
    file: Uuid,
) -> Result<Download, Error> {
    sqlx::query_as(
        "SELECT a.file_name,a.kind,a.content FROM ops.ticket_attachments a
      JOIN ops.ticket_entries e ON e.id=a.ticket_entry_id WHERE a.id=$1 AND e.ticket_id=$2",
    )
    .bind(file)
    .bind(ticket)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::Missing)
}
