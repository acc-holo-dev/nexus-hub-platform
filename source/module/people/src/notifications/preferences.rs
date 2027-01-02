use sqlx::{Postgres, Transaction};
use uuid::Uuid;

#[derive(sqlx::FromRow)]
pub struct Preferences {
    pub reply: bool,
    pub closed: bool,
}

pub async fn get(
    tx: &mut Transaction<'_, Postgres>,
    account: Uuid,
) -> Result<Preferences, sqlx::Error> {
    sqlx::query_as(
        "SELECT
            COALESCE(bool_and(enabled) FILTER (WHERE category='support_reply'), true) AS reply,
            COALESCE(bool_and(enabled) FILTER (WHERE category='support_closed'), true) AS closed
        FROM ops.notification_preferences WHERE account_id=$1 AND channel='in_app'",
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
        VALUES ($1,'support_closed','in_app',$2),($1,'support_reply','in_app',$3)
        ON CONFLICT (account_id,category,channel) DO UPDATE
        SET enabled=EXCLUDED.enabled,updated_at=clock_timestamp()
        WHERE ops.notification_preferences.enabled IS DISTINCT FROM EXCLUDED.enabled",
    )
    .bind(account)
    .bind(value.closed)
    .bind(value.reply)
    .execute(&mut **tx)
    .await?;
    Ok(())
}
