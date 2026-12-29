pub mod http;

use std::sync::Arc;

use argon2::{
    Argon2, PasswordHash, PasswordHasher, PasswordVerifier,
    password_hash::{SaltString, rand_core::OsRng},
};
use axum::http::{HeaderMap, HeaderValue, header};
use cookie::{Cookie, SameSite};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::error::Failure;

pub struct Actor {
    pub id: Uuid,
    pub display_name: String,
    pub csrf: String,
}

pub type Viewer = Option<Actor>;

#[derive(Clone)]
pub struct Passwords {
    slots: Arc<Semaphore>,
    dummy: Arc<str>,
}

impl Passwords {
    pub async fn new(workers: usize) -> anyhow::Result<Self> {
        let dummy = tokio::task::spawn_blocking(|| encode_password(&token())).await??;
        Ok(Self {
            slots: Arc::new(Semaphore::new(workers)),
            dummy: dummy.into(),
        })
    }

    pub async fn hash(&self, password: String) -> Result<String, Failure> {
        self.run(move || encode_password(&password)).await
    }

    pub async fn matches(&self, password: String, hash: Option<String>) -> Result<bool, Failure> {
        let dummy = self.dummy.clone();
        self.run(move || {
            let hash = PasswordHash::new(hash.as_deref().unwrap_or(&dummy))?;
            Ok(Argon2::default()
                .verify_password(password.as_bytes(), &hash)
                .is_ok())
        })
        .await
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
    ) -> Result<T, Failure> {
        let permit = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| Failure::Busy)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            work()
        })
        .await
        .map_err(anyhow::Error::from)?
        .map_err(Failure::Internal)
    }
}

fn encode_password(value: &str) -> anyhow::Result<String> {
    Ok(Argon2::default()
        .hash_password(value.as_bytes(), &SaltString::generate(&mut OsRng))?
        .to_string())
}

pub fn email(value: &str) -> Option<String> {
    let normalized = value.trim().to_ascii_lowercase();
    let (local, domain) = normalized.split_once('@')?;
    if normalized.len() > 254
        || !normalized.is_ascii()
        || local.is_empty()
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
        || domain.contains('@')
        || normalized
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
    {
        return None;
    }
    Some(normalized)
}

pub fn username(value: &str) -> Option<String> {
    let normalized = value.trim().to_ascii_lowercase();
    if !(3..=24).contains(&normalized.len())
        || !normalized
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return None;
    }
    Some(normalized)
}

pub fn token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn valid_token(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub fn matches_csrf(expected: &str, submitted: &str) -> bool {
    valid_token(expected)
        && valid_token(submitted)
        && bool::from(expected.as_bytes().ct_eq(submitted.as_bytes()))
}

pub fn stored_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(Cookie::split_parse)
        .filter_map(Result::ok)
        .find(|cookie| cookie.name() == name && valid_token(cookie.value()))
        .map(|cookie| cookie.value().to_owned())
}

pub fn session_name(secure: bool) -> &'static str {
    if secure {
        "__Host-nexus_session"
    } else {
        "nexus_session"
    }
}

pub fn csrf_name(secure: bool) -> &'static str {
    if secure {
        "__Host-nexus_anon"
    } else {
        "nexus_anon"
    }
}

pub fn cookie_header(name: &'static str, value: String, secure: bool, max_age: i64) -> HeaderValue {
    let cookie = Cookie::build((name, value))
        .path("/")
        .http_only(true)
        .secure(secure)
        .same_site(SameSite::Lax)
        .max_age(cookie::time::Duration::seconds(max_age))
        .build();
    HeaderValue::from_str(&cookie.to_string()).expect("generated cookie is valid")
}

pub struct NewSession {
    pub token: String,
    csrf: String,
}

impl NewSession {
    pub const TTL_SECONDS: i64 = 7 * 24 * 60 * 60;

    pub fn new() -> Self {
        Self {
            token: token(),
            csrf: token(),
        }
    }

    pub async fn insert(&self, db: &mut PgConnection, account_id: Uuid) -> Result<(), sqlx::Error> {
        sqlx::query("INSERT INTO sessions (token_hash, account_id, csrf, expires_at) VALUES ($1, $2, $3, now() + $4 * interval '1 second')")
            .bind(Sha256::digest(&self.token).to_vec())
            .bind(account_id)
            .bind(&self.csrf)
            .bind(Self::TTL_SECONDS as f64)
            .execute(db).await?;
        Ok(())
    }
}

pub async fn resolve(pool: &PgPool, token: &str) -> Result<Viewer, sqlx::Error> {
    let found = sqlx::query_as::<_, (Uuid, String, String)>(
        "SELECT a.id, p.display_name, s.csrf
         FROM sessions s JOIN accounts a ON a.id = s.account_id
         JOIN profiles p ON p.account_id = a.id
         WHERE s.token_hash = $1 AND s.expires_at > now()",
    )
    .bind(Sha256::digest(token).to_vec())
    .fetch_optional(pool)
    .await?;
    Ok(found.map(|(id, display_name, csrf)| Actor {
        id,
        display_name,
        csrf,
    }))
}

pub async fn credentials(
    pool: &PgPool,
    email: &str,
) -> Result<Option<(Uuid, String)>, sqlx::Error> {
    sqlx::query_as("SELECT id, password_hash FROM accounts WHERE email = $1")
        .bind(email)
        .fetch_optional(pool)
        .await
}

pub async fn create(
    db: &mut PgConnection,
    id: Uuid,
    email: &str,
    username: &str,
    hash: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO accounts (id, email, username, password_hash) VALUES ($1, $2, $3, $4)",
    )
    .bind(id)
    .bind(email)
    .bind(username)
    .bind(hash)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn revoke(pool: &PgPool, token: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
        .bind(Sha256::digest(token).to_vec())
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn remove_expired(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM sessions WHERE expires_at <= now()")
        .execute(pool)
        .await?;
    Ok(())
}
