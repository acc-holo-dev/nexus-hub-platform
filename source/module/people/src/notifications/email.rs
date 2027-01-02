use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

pub(super) async fn enqueue(
    tx: &mut Transaction<'_, Postgres>,
    ticket: Uuid,
    kind: &str,
    event: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO ops.notification_email_deliveries
           (id,account_id,event_id,kind,email_verified_at,consent_at)
         SELECT $1,a.id,$4,$3,a.email_verified_at,p.updated_at
         FROM ops.tickets t JOIN people.accounts a ON a.id=t.requester
         JOIN ops.notification_preferences p ON p.account_id=a.id
           AND p.category=$3 AND p.channel='email' AND p.enabled
         WHERE t.id=$2 AND a.status='active' AND a.email_verified_at IS NOT NULL
         ON CONFLICT (kind,event_id) DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(ticket)
    .bind(kind)
    .bind(event)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[derive(sqlx::FromRow)]
pub struct Job {
    pub id: Uuid,
    pub attempt: i16,
    pub reply: bool,
}

pub async fn claim(pool: &PgPool) -> Result<Option<Job>, sqlx::Error> {
    sqlx::query_as(
        "WITH candidate AS (
            SELECT id FROM ops.notification_email_deliveries
            WHERE (state='queued' AND next_attempt_at<=clock_timestamp())
               OR (state='sending' AND lease_until<=clock_timestamp())
            ORDER BY next_attempt_at,id LIMIT 1 FOR UPDATE SKIP LOCKED
         ), claimed AS (
            UPDATE ops.notification_email_deliveries d
            SET state=CASE WHEN attempt=5 THEN 'failed' ELSE 'sending' END,
                lease_until=CASE WHEN attempt<5 THEN clock_timestamp()+interval '30 seconds' END,
                finished_at=CASE WHEN attempt=5 THEN clock_timestamp() END,
                attempt=LEAST(attempt+1,5)
            FROM candidate c WHERE d.id=c.id
            RETURNING d.id,d.attempt,d.kind,d.state
         )
         SELECT id,attempt,kind='support_reply' AS reply FROM claimed WHERE state='sending'",
    )
    .fetch_optional(pool)
    .await
}

pub async fn lock_job(tx: &mut Transaction<'_, Postgres>, job: &Job) -> Result<bool, sqlx::Error> {
    let found: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM ops.notification_email_deliveries
         WHERE id=$1 AND attempt=$2 AND state='sending' AND lease_until>clock_timestamp() FOR UPDATE",
    )
    .bind(job.id)
    .bind(job.attempt)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(found.is_some())
}

pub async fn recipient(
    tx: &mut Transaction<'_, Postgres>,
    job: &Job,
) -> Result<Option<String>, sqlx::Error> {
    // Блокировки удерживают проверенный адрес и согласие до окончания SMTP-запроса.
    sqlx::query_scalar(
        "SELECT a.email_delivery FROM ops.notification_email_deliveries d
         JOIN people.accounts a ON a.id=d.account_id AND a.email_verified_at=d.email_verified_at
         JOIN ops.notification_preferences p ON p.account_id=a.id AND p.category=d.kind
           AND p.channel='email' AND p.updated_at=d.consent_at
         WHERE d.id=$1 AND a.status='active' AND p.enabled
         FOR SHARE OF a,p",
    )
    .bind(job.id)
    .fetch_optional(&mut **tx)
    .await
}

pub enum Outcome {
    Accepted,
    Retry,
    Failed,
    Cancelled,
}

pub async fn finish(
    tx: &mut Transaction<'_, Postgres>,
    job: &Job,
    outcome: Outcome,
) -> Result<(), sqlx::Error> {
    let (state, delay) = match outcome {
        Outcome::Accepted => ("sent", 0),
        Outcome::Cancelled => ("cancelled", 0),
        Outcome::Retry if job.attempt < 5 => {
            ("queued", 10 * 2_i32.pow(u32::from(job.attempt as u16 - 1)))
        }
        Outcome::Failed | Outcome::Retry => ("failed", 0),
    };
    sqlx::query(
        "UPDATE ops.notification_email_deliveries SET state=$3,lease_until=NULL,
            next_attempt_at=clock_timestamp()+make_interval(secs=>$4),
            finished_at=CASE WHEN $3<>'queued' THEN clock_timestamp() END
         WHERE id=$1 AND attempt=$2 AND state='sending'",
    )
    .bind(job.id)
    .bind(job.attempt)
    .bind(state)
    .bind(f64::from(delay))
    .execute(&mut **tx)
    .await?;
    Ok(())
}
