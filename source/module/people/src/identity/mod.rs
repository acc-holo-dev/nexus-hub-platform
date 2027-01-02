mod profile;
mod registration;
pub(crate) use registration::valid_email;
mod session;

use std::{fmt, sync::Arc};

use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::sync::Semaphore;
use uuid::Uuid;

pub use profile::{PrivateProfile, PublicProfile};
pub use registration::PendingConfirmation;
pub use session::{Login, Principal, SessionInfo};

#[derive(Debug)]
pub enum IdentityError {
    Invalid(&'static str),
    Conflict,
    Credentials,
    InvalidConfirmation,
    SessionExpired,
    SessionMissing,
    Busy,
    Store(sqlx::Error),
    Crypto,
}

impl From<sqlx::Error> for IdentityError {
    fn from(error: sqlx::Error) -> Self {
        Self::Store(error)
    }
}

#[derive(Clone)]
pub struct Identity {
    pool: PgPool,
    hashing: Arc<Semaphore>,
    dummy_hash: Arc<str>,
}

impl Identity {
    pub fn new(pool: PgPool) -> Result<Self, IdentityError> {
        let dummy_hash = encode_password(&Token::generate()?.encoded())?;
        Ok(Self {
            pool,
            hashing: Arc::new(Semaphore::new(2)),
            dummy_hash: dummy_hash.into(),
        })
    }

    async fn password_task<T: Send + 'static>(
        &self,
        task: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, IdentityError> {
        // Ограничиваем CPU и память Argon2 независимо от размера пула HTTP.
        let permit = self
            .hashing
            .clone()
            .try_acquire_owned()
            .map_err(|_| IdentityError::Busy)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            task()
        })
        .await
        .map_err(|_| IdentityError::Crypto)
    }

    async fn hash_password(&self, password: String) -> Result<String, IdentityError> {
        self.password_task(move || encode_password(&password))
            .await?
    }

    async fn verify_password(&self, password: String, phc: String) -> Result<bool, IdentityError> {
        self.password_task(move || {
            let parsed = PasswordHash::new(&phc).map_err(|_| IdentityError::Crypto)?;
            Ok(Argon2::default()
                .verify_password(password.as_bytes(), &parsed)
                .is_ok())
        })
        .await?
    }
}

fn encode_password(password: &str) -> Result<String, IdentityError> {
    let mut random = [0; 16];
    OsRng
        .try_fill_bytes(&mut random)
        .map_err(|_| IdentityError::Crypto)?;
    let salt = SaltString::encode_b64(&random).map_err(|_| IdentityError::Crypto)?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|phc| phc.to_string())
        .map_err(|_| IdentityError::Crypto)
}

pub struct Token([u8; 32]);

impl Token {
    pub fn generate() -> Result<Self, IdentityError> {
        let mut bytes = [0; 32];
        OsRng
            .try_fill_bytes(&mut bytes)
            .map_err(|_| IdentityError::Crypto)?;
        Ok(Self(bytes))
    }

    pub fn parse(hex: &str) -> Option<Self> {
        if hex.len() != 64
            || !hex
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        {
            return None;
        }
        let mut token = [0; 32];
        for (index, byte) in token.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[2 * index..2 * index + 2], 16).ok()?;
        }
        Some(Self(token))
    }

    pub fn encoded(&self) -> String {
        hex(&self.0)
    }

    pub(crate) fn digest(&self) -> [u8; 32] {
        Sha256::digest(self.0).into()
    }

    pub fn csrf(&self) -> String {
        let mut digest = Sha256::new();
        digest.update(b"nexus-hub:csrf:v1:");
        digest.update(self.0);
        hex(&digest.finalize())
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Token([redacted])")
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(result, "{byte:02x}");
    }
    result
}

fn valid_username(value: &str) -> bool {
    (3..=24).contains(&value.len())
        && value
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_'))
}

fn new_id() -> Uuid {
    Uuid::now_v7()
}
