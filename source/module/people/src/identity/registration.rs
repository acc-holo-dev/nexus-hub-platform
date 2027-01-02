use sqlx::{Postgres, Transaction};

use super::{Identity, IdentityError, Token, new_id, valid_username};

pub struct PendingConfirmation {
    pub(super) transaction: Transaction<'static, Postgres>,
    pub username: String,
    pub recipient: String,
    pub token: Token,
}

impl PendingConfirmation {
    pub async fn commit(self) -> Result<(), IdentityError> {
        self.transaction.commit().await?;
        Ok(())
    }
}

impl Identity {
    pub async fn register(
        &self,
        username: &str,
        email: &str,
        password: String,
    ) -> Result<PendingConfirmation, IdentityError> {
        let username = username.trim().to_ascii_lowercase();
        let email = email.trim();
        if !valid_username(&username) {
            return Err(IdentityError::Invalid(
                "Логин должен содержать 3–24 латинские буквы, цифры или подчёркивания.",
            ));
        }
        if !valid_email(email) {
            return Err(IdentityError::Invalid("Введите корректный email."));
        }
        if password.chars().count() < 15 || password.len() > 256 {
            return Err(IdentityError::Invalid(
                "Пароль должен содержать не менее 15 символов и занимать до 256 байт.",
            ));
        }
        let password_phc = self.hash_password(password).await?;
        let account_id = new_id();
        let mut transaction = self.pool.begin().await?;

        sqlx::query("INSERT INTO people.accounts (id, public_id, email_norm, email_delivery, password_phc) VALUES ($1, $2, $3, $4, $5)")
            .bind(account_id)
            .bind(new_id())
            .bind(email.to_ascii_lowercase())
            .bind(email)
            .bind(password_phc)
            .execute(&mut *transaction)
            .await
            .map_err(unique_conflict)?;

        sqlx::query("INSERT INTO people.usernames (key, account_id) VALUES ($1, $2)")
            .bind(&username)
            .bind(account_id)
            .execute(&mut *transaction)
            .await
            .map_err(unique_conflict)?;

        sqlx::query("INSERT INTO people.profiles (account_id, display_name) VALUES ($1, $2)")
            .bind(account_id)
            .bind(&username)
            .execute(&mut *transaction)
            .await?;

        let token = write_challenge(&mut transaction, account_id).await?;
        Ok(PendingConfirmation {
            transaction,
            username,
            recipient: email.to_owned(),
            token,
        })
    }

    pub async fn confirm_email(&self, token: &Token) -> Result<(), IdentityError> {
        let digest = token.digest();
        let mut transaction = self.pool.begin().await?;
        // Обновление аккаунта и использование кода происходят одним коммитом.
        let account_id: Option<uuid::Uuid> = sqlx::query_scalar(
            "SELECT a.id FROM people.accounts a JOIN people.challenges c ON a.id = c.account_id
             WHERE c.digest = $1 AND c.purpose = 'email_verify' AND a.status = 'pending' FOR UPDATE OF a",
        )
        .bind(digest.as_slice())
        .fetch_optional(&mut *transaction)
        .await?;
        let account_id = account_id.ok_or(IdentityError::InvalidConfirmation)?;
        let result = sqlx::query(
            "UPDATE people.challenges SET used_at = now()
             WHERE digest = $1 AND account_id = $2 AND used_at IS NULL AND expires_at > now()",
        )
        .bind(digest.as_slice())
        .bind(account_id)
        .execute(&mut *transaction)
        .await?;
        if result.rows_affected() != 1 {
            return Err(IdentityError::InvalidConfirmation);
        }
        sqlx::query("UPDATE people.accounts SET status = 'active', email_verified_at = now(), updated_at = now() WHERE id = $1")
            .bind(account_id)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(())
    }
}

pub(super) async fn write_challenge(
    transaction: &mut Transaction<'_, Postgres>,
    account_id: uuid::Uuid,
) -> Result<Token, IdentityError> {
    let token = Token::generate()?;
    sqlx::query(
        "INSERT INTO people.challenges (id, account_id, purpose, digest, expires_at)
             VALUES ($1, $2, 'email_verify', $3, now() + interval '30 minutes')",
    )
    .bind(new_id())
    .bind(account_id)
    .bind(token.digest().as_slice())
    .execute(&mut **transaction)
    .await?;
    Ok(token)
}

fn unique_conflict(error: sqlx::Error) -> IdentityError {
    if error
        .as_database_error()
        .is_some_and(|db| db.is_unique_violation())
    {
        IdentityError::Conflict
    } else {
        error.into()
    }
}

pub(crate) fn valid_email(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    (1..=64).contains(&local.len())
        && email.len() <= 254
        && local
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._%+-".contains(&byte))
        && !local.starts_with('.')
        && !local.ends_with('.')
        && !local.contains("..")
        && domain.contains('.')
        && domain.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}
