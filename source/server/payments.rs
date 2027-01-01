//! Только локальный провайдер. Сетевого клиента и банковских секретов нет.
use crate::view::AppError;
use nexus_market::commerce::Order;
use sqlx::PgPool;
use std::{env, net::SocketAddr};
use uuid::Uuid;

#[derive(Clone, Copy)]
pub struct Mock {
    pub bps: u16,
    outcome: Outcome,
}
#[derive(Clone, Copy)]
enum Outcome {
    Success,
    Decline,
    Timeout,
    Offline,
}

impl Mock {
    pub fn config(address: SocketAddr) -> Result<Option<Self>, &'static str> {
        let setting = |key, default: &str| match env::var(key) {
            Ok(value) => Ok(value),
            Err(env::VarError::NotPresent) => Ok(default.to_string()),
            Err(_) => Err("Invalid Mock configuration"),
        };
        match setting("NEXUS_PAYMENTS", "off")?.as_str() {
            "off" => return Ok(None),
            "mock" if address.ip().is_loopback() && setting("NEXUS_ENV", "")? == "test" => (),
            _ => return Err("Mock требует NEXUS_ENV=test и loopback"),
        }
        let bps = setting("NEXUS_MOCK_BPS", "1000")?
            .parse::<u16>()
            .ok()
            .filter(|v| (1..10000).contains(v))
            .ok_or("Invalid NEXUS_MOCK_BPS")?;
        let outcome = match setting("NEXUS_MOCK_OUTCOME", "success")?.as_str() {
            "success" => Outcome::Success,
            "offline" => Outcome::Offline,
            "decline" => Outcome::Decline,
            "timeout" => Outcome::Timeout,
            _ => return Err("Invalid NEXUS_MOCK_OUTCOME"),
        };
        Ok(Some(Self { bps, outcome }))
    }

    // Отдельная фиксация после COMMIT заказа. Таймаут теряет ответ, но не запись.
    pub async fn submit(self, pool: &PgPool, order: &Order) -> Result<bool, AppError> {
        if matches!(self.outcome, Outcome::Offline) {
            return Err(AppError::Store);
        }
        let inserted=sqlx::query("WITH receipt AS (
 INSERT INTO mock.receipts(order_key,id,amount,currency,confirmed) VALUES($1,$2,$3,$4,$5)
 ON CONFLICT(order_key) DO NOTHING RETURNING *)
 INSERT INTO mock.notifications(id,receipt,merchant,order_id,amount,currency,status)
 SELECT id,id,'nexus-test',order_key,amount,currency,CASE WHEN confirmed THEN 'paid' ELSE 'declined' END FROM receipt")
 .bind(order.id).bind(Uuid::now_v7()).bind(order.amount).bind(&order.currency).bind(!matches!(self.outcome,Outcome::Decline))
 .execute(pool).await.map_err(|_|AppError::Store)?;
        Ok(inserted.rows_affected() == 1 && matches!(self.outcome, Outcome::Timeout))
    }

    pub async fn lookup(pool: &PgPool, order: &Order) -> Result<Option<(Uuid, bool)>, AppError> {
        sqlx::query_as("SELECT id,confirmed FROM mock.receipts WHERE order_key=$1 AND amount=$2 AND currency=$3")
 .bind(order.id).bind(order.amount).bind(&order.currency).fetch_optional(pool).await.map_err(|_|AppError::Store)
    }
}
