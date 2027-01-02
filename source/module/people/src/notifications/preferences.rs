use sqlx::{Postgres, Transaction};
use uuid::Uuid;

#[derive(sqlx::FromRow)]
pub struct Preferences {
    pub reply: bool,
    pub closed: bool,
    pub email_reply: bool,
    pub email_closed: bool,
}

pub async fn get(
    tx: &mut Transaction<'_, Postgres>,
    account: Uuid,
) -> Result<Preferences, sqlx::Error> {
    sqlx::query_as(
        "SELECT
            COALESCE(bool_and(enabled) FILTER (WHERE channel='in_app' AND category='support_reply'), true) AS reply,
            COALESCE(bool_and(enabled) FILTER (WHERE channel='in_app' AND category='support_closed'), true) AS closed,
            COALESCE(bool_and(enabled) FILTER (WHERE channel='email' AND category='support_reply'), false) AS email_reply,
            COALESCE(bool_and(enabled) FILTER (WHERE channel='email' AND category='support_closed'), false) AS email_closed
        FROM ops.notification_preferences WHERE account_id=$1",
    )
    .bind(account)
    .fetch_one(&mut **tx)
    .await
}

pub async fn set(
    tx: &mut Transaction<'_, Postgres>,
    account: Uuid,
    value: Preferences,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO ops.notification_preferences(account_id,category,channel,enabled)
        VALUES ($1,'support_closed','in_app',$2),($1,'support_reply','in_app',$3),
               ($1,'support_closed','email',$4),($1,'support_reply','email',$5)
        ON CONFLICT (account_id,category,channel) DO UPDATE
        SET enabled=EXCLUDED.enabled,
            updated_at=GREATEST(clock_timestamp(),ops.notification_preferences.updated_at+interval '1 microsecond')
        WHERE ops.notification_preferences.enabled IS DISTINCT FROM EXCLUDED.enabled",
    )
    .bind(account)
    .bind(value.closed)
    .bind(value.reply)
    .bind(value.email_closed)
    .bind(value.email_reply)
    .execute(&mut **tx)
    .await?;
    Ok(())
}
