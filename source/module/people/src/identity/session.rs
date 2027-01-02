use nexus_foundation::{Page, Pagination};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::{
    Identity, IdentityError, Token, new_id,
    registration::{PendingConfirmation, write_challenge},
};

#[derive(Clone)]
pub struct Principal {
    pub session_id: Uuid,
    pub username: String,
    pub(super) account_id: Uuid,
}

impl Principal {
    /// Блокирует активный сеанс в транзакции вызывающего сценария.
    pub async fn lock(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
    ) -> Result<(), IdentityError> {
        lock_current_session(transaction, self).await
    }

    pub fn account_id(&self) -> Uuid {
        self.account_id
    }
}

pub struct SessionInfo {
    pub id: Uuid,
}

pub enum Login {
    Session(Token),
    NeedsConfirmation(Option<PendingConfirmation>),
}

impl Identity {
    pub async fn login(&self, login: &str, password: String) -> Result<Login, IdentityError> {
        let login = login.trim().to_ascii_lowercase();
        if login.len() > 254 || password.len() > 256 {
            return Err(IdentityError::Credentials);
        }
        let candidate: Option<(Uuid, String, String, String)> = sqlx::query_as(
            "SELECT a.id, a.password_phc, u.key, a.email_delivery
             FROM people.accounts a JOIN people.usernames u ON a.id = u.account_id
             WHERE u.kind = 'current' AND (a.email_norm = $1 OR u.key = $1)",
        )
        .bind(login)
        .fetch_optional(&self.pool)
        .await?;
        let hash = candidate
            .as_ref()
            .map(|(_, hash, _, _)| hash.as_str())
            .unwrap_or(&self.dummy_hash);
        let valid = self.verify_password(password, hash.to_owned()).await?;
        let (account_id, _, username, recipient) = candidate
            .filter(|_| valid)
            .ok_or(IdentityError::Credentials)?;
        let mut transaction = self.pool.begin().await?;
        let Some((status, epoch)) = sqlx::query_as::<_, (String, i64)>(
            "SELECT status, auth_epoch FROM people.accounts WHERE id = $1 FOR UPDATE",
        )
        .bind(account_id)
        .fetch_optional(&mut *transaction)
        .await?
        else {
            return Err(IdentityError::Credentials);
        };

        if status != "active" {
            let recently_sent: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM people.challenges
             WHERE account_id = $1 AND used_at IS NULL
             AND expires_at > now() + interval '29 minutes')",
            )
            .bind(account_id)
            .fetch_one(&mut *transaction)
            .await?;
            if recently_sent {
                return Ok(Login::NeedsConfirmation(None));
            }
            sqlx::query("UPDATE people.challenges SET used_at = now() WHERE account_id = $1 AND used_at IS NULL")
                .bind(account_id)
                .execute(&mut *transaction)
                .await?;
            let token = write_challenge(&mut transaction, account_id).await?;
            return Ok(Login::NeedsConfirmation(Some(PendingConfirmation {
                transaction,
                username,
                recipient,
                token,
            })));
        }

        let token = Token::generate()?;
        sqlx::query(
            "INSERT INTO people.sessions (id, account_id, subject_hash, auth_epoch, idle_until, absolute_until)
             VALUES ($1, $2, $3, $4, now() + interval '30 minutes', now() + interval '30 days')",
        )
        .bind(new_id())
        .bind(account_id)
        .bind(token.digest().as_slice())
        .bind(epoch)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(Login::Session(token))
    }

    pub async fn principal(&self, token: &Token) -> Result<Option<Principal>, IdentityError> {
        let mut transaction = self.pool.begin().await?;
        let Some(principal) = find_principal(&mut transaction, token).await? else {
            return Ok(None);
        };
        // Продлеваем idle не чаще раза в минуту, всегда в пределах абсолютного срока.
        sqlx::query(
            "UPDATE people.sessions SET idle_until = LEAST(absolute_until, now() + interval '30 minutes')
             WHERE id = $1 AND revoked_at IS NULL AND idle_until > now()
             AND idle_until < LEAST(absolute_until, now() + interval '29 minutes')",
        )
        .bind(principal.session_id)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(Some(principal))
    }

    /// Фоновая лента не продлевает срок бездействия.
    pub async fn passive_principal(
        &self,
        token: &Token,
    ) -> Result<Option<Principal>, IdentityError> {
        let mut connection = self.pool.acquire().await?;
        find_principal(&mut connection, token).await
    }

    pub async fn sessions(
        &self,
        principal: &Principal,
        page: Pagination,
    ) -> Result<Page<SessionInfo>, IdentityError> {
        let (at, id, limit) = page.bounds();
        let rows = sqlx::query_as(
            "SELECT id, (extract(epoch FROM issued_at) * 1000000)::bigint
             FROM people.sessions WHERE account_id = $1 AND id <> $2 AND auth_epoch = (
                   SELECT auth_epoch FROM people.accounts WHERE id = $1)
               AND revoked_at IS NULL AND idle_until > now() AND absolute_until > now()
               AND ($3::bigint IS NULL OR (issued_at, id) <
                    (TIMESTAMPTZ 'epoch' + $3::bigint * interval '1 microsecond', $4::uuid))
             ORDER BY issued_at DESC, id DESC LIMIT $5",
        )
        .bind(principal.account_id)
        .bind(principal.session_id)
        .bind(at)
        .bind(id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(Page::from_rows(rows, |(id, at)| {
            (SessionInfo { id }, at, id)
        }))
    }

    pub async fn revoke(&self, principal: &Principal, target: Uuid) -> Result<(), IdentityError> {
        let mut transaction = self.pool.begin().await?;
        lock_current_session(&mut transaction, principal).await?;
        let result = sqlx::query(
            "UPDATE people.sessions SET revoked_at = now()
             WHERE account_id = $1 AND id = $2 AND revoked_at IS NULL",
        )
        .bind(principal.account_id)
        .bind(target)
        .execute(&mut *transaction)
        .await?;
        if result.rows_affected() != 1 {
            return Err(IdentityError::SessionMissing);
        }
        transaction.commit().await?;
        Ok(())
    }
}

async fn find_principal(
    connection: &mut sqlx::PgConnection,
    token: &Token,
) -> Result<Option<Principal>, IdentityError> {
    let ids: Option<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT s.id, s.account_id, u.key FROM people.sessions s
             JOIN people.accounts a ON a.id = s.account_id
             JOIN people.usernames u ON u.account_id = s.account_id AND u.kind = 'current'
             WHERE s.subject_hash = $1 AND s.revoked_at IS NULL AND s.idle_until > now()
             AND s.absolute_until > now() AND a.status = 'active' AND a.auth_epoch = s.auth_epoch",
    )
    .bind(token.digest().as_slice())
    .fetch_optional(connection)
    .await?;
    Ok(ids.map(|(session_id, account_id, username)| Principal {
        username,
        session_id,
        account_id,
    }))
}

pub(super) async fn lock_current_session(
    transaction: &mut Transaction<'_, Postgres>,
    principal: &Principal,
) -> Result<(), IdentityError> {
    let account: Option<Uuid> = sqlx::query_scalar(
        "SELECT a.id FROM people.accounts a WHERE a.id = $1 AND a.status = 'active' FOR SHARE",
    )
    .bind(principal.account_id)
    .fetch_optional(&mut **transaction)
    .await?;
    if account.is_none() {
        return Err(IdentityError::SessionExpired);
    }
    let valid: Option<Uuid> = sqlx::query_scalar(
        "SELECT s.id FROM people.sessions s JOIN people.accounts a ON a.id = s.account_id
             WHERE s.id = $1 AND s.account_id = $2 AND s.revoked_at IS NULL
             AND s.idle_until > now() AND s.absolute_until > now() AND s.auth_epoch = a.auth_epoch
             FOR UPDATE OF s",
    )
    .bind(principal.session_id)
    .bind(principal.account_id)
    .fetch_optional(&mut **transaction)
    .await?;
    valid.map(|_| ()).ok_or(IdentityError::SessionExpired)
}

impl Identity {
    pub async fn confirm_password(
        &self,
        user: &Principal,
        password: String,
    ) -> Result<(), IdentityError> {
        if password.len() > 256 {
            return Err(IdentityError::Credentials);
        }
        let hash: String = sqlx::query_scalar(
            "SELECT password_phc FROM people.accounts WHERE id=$1 AND status='active'",
        )
        .bind(user.account_id())
        .fetch_one(&self.pool)
        .await?;
        if self.verify_password(password, hash).await? {
            Ok(())
        } else {
            Err(IdentityError::Credentials)
        }
    }
}
