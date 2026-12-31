mod moderation;
mod storage;

use sqlx::PgPool;
use uuid::Uuid;

pub use storage::{Archive, ScanClaim};

#[derive(Clone)]
pub struct Resources(PgPool);

#[derive(Debug)]
pub enum Error {
    Invalid(&'static str),
    NotFound,
    Forbidden,
    Conflict,
    Quota,
    CapacityUnavailable,
    Database(sqlx::Error),
}

impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

#[derive(sqlx::FromRow)]
pub struct Resource {
    pub id: Uuid,
    pub title: String,
    pub description: String,
}

#[derive(sqlx::FromRow)]
pub struct Version {
    pub id: Uuid,
    pub state: String,
    pub reason: String,
}

#[derive(sqlx::FromRow)]
pub struct ReviewItem {
    pub paid: bool,
    pub version_id: Uuid,
    pub title: String,
    pub description: String,
    pub author: String,
    pub remaining: i64,
    pub oldest_seconds: i64,
}

#[derive(Clone, Copy)]
pub enum Review {
    Offer,
    Approve,
    Reject,
}

impl Resources {
    pub fn new(pool: PgPool) -> Self {
        Self(pool)
    }
}
