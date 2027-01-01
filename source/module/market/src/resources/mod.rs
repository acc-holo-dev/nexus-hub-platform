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
pub struct Listing {
    pub id: Uuid,
    pub version: Uuid,
    pub title: String,
    pub description: String,
    pub author: String,
    pub published: String,
    pub size: String,
    pub covered: bool,
    pub category: String,
    pub micros: i64,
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
    pub slots: Vec<i16>,
    pub covered: bool,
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

pub const CATEGORIES: [(&str, &str); 6] = [
    ("scripts", "Скрипты"),
    ("maps", "Карты"),
    ("vehicles", "Транспорт"),
    ("graphics", "Графика"),
    ("tools", "Инструменты"),
    ("other", "Прочее"),
];
pub fn valid_category(value: &str) -> bool {
    CATEGORIES.iter().any(|(key, _)| *key == value)
}
impl Listing {
    pub fn category_name(&self) -> &str {
        CATEGORIES
            .iter()
            .find(|(key, _)| *key == self.category)
            .map(|(_, name)| *name)
            .unwrap_or("Прочее")
    }
}
