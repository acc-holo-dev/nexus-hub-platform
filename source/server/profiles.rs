pub mod http;

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

pub struct PublicProfile {
    pub display_name: String,
    pub username: String,
    pub bio: String,
}

pub async fn create(
    db: &mut PgConnection,
    account_id: Uuid,
    display_name: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO profiles (account_id, display_name) VALUES ($1, $2)")
        .bind(account_id)
        .bind(display_name)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn public(pool: &PgPool, account_id: Uuid) -> Result<Option<PublicProfile>, sqlx::Error> {
    let found = sqlx::query_as::<_, (String, String, String)>(
        "SELECT p.display_name, a.username, p.bio
         FROM profiles p JOIN accounts a ON a.id = p.account_id WHERE p.account_id = $1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.map(|(display_name, username, bio)| PublicProfile {
        display_name,
        username,
        bio,
    }))
}

pub async fn update(
    pool: &PgPool,
    account_id: Uuid,
    csrf: &str,
    display_name: &str,
    bio: &str,
) -> Result<bool, sqlx::Error> {
    // Bind this write to the session that rendered the form, even after its
    // initial request lookup. No form field can select the target account.
    let mut tx = pool.begin().await?;
    let session = sqlx::query_scalar::<_, bool>(
        "SELECT true FROM sessions
         WHERE account_id = $1 AND csrf = $2 AND expires_at > clock_timestamp()
         FOR UPDATE",
    )
    .bind(account_id)
    .bind(csrf)
    .fetch_optional(&mut *tx)
    .await?;
    if session.is_none() {
        tx.rollback().await?;
        return Ok(false);
    }
    let changed =
        sqlx::query("UPDATE profiles SET display_name = $2, bio = $3 WHERE account_id = $1")
            .bind(account_id)
            .bind(display_name)
            .bind(bio)
            .execute(&mut *tx)
            .await?;
    tx.commit().await?;
    Ok(changed.rows_affected() == 1)
}
