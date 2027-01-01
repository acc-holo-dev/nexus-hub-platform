use crate::view::AppError;
use nexus_market::commerce::LICENSE;
use sqlx::PgPool;
use uuid::Uuid;

// Входящий ID служит только указателем. Поля читаем у самого Mock.
pub async fn apply(pool: &PgPool, event: Uuid) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    let (order, receipt, seller, amount, fee): (Uuid, Uuid, Uuid, i64, i64) = sqlx::query_as(
        "SELECT o.id,r.id,o.seller,o.amount,o.fee FROM mock.notifications n
 JOIN mock.receipts r ON r.id=n.receipt AND r.order_key=n.order_id AND r.confirmed
 JOIN market.orders o ON o.id=r.order_key AND o.amount=r.amount AND o.currency=r.currency
 WHERE n.id=$1 AND n.merchant='nexus-test' AND n.status='paid'
 AND n.amount=r.amount AND n.currency=r.currency AND o.license=$2 FOR UPDATE OF o",
    )
    .bind(event)
    .bind(LICENSE)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::NotFound)?;

    // Разные ID события, сверка и повтор после неизвестного COMMIT делят блокировку заказа.
    let done: Option<Uuid> =
        sqlx::query_scalar("SELECT receipt FROM market.settlements WHERE order_id=$1")
            .bind(order)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(previous) = done {
        if previous != receipt {
            return Err(AppError::CheckoutConflict);
        }
    } else {
        let (sale, expense) =
            nexus_money::finance::settlement::sale(&mut tx, order, seller, amount, fee)
                .await
                .map_err(|_| AppError::Store)?;
        sqlx::query(
            "INSERT INTO market.settlements(order_id,receipt,sale,expense) VALUES($1,$2,$3,$4)",
        )
        .bind(order)
        .bind(receipt)
        .bind(sale)
        .bind(expense)
        .execute(&mut *tx)
        .await?;
        sqlx::query("INSERT INTO market.entitlements(order_id) VALUES($1)")
            .bind(order)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO market.outbox(order_id,topic) VALUES($1,'order.paid')")
            .bind(order)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query(
        "INSERT INTO market.payment_events(id,order_id) VALUES($1,$2) ON CONFLICT(id) DO NOTHING",
    )
    .bind(event)
    .bind(order)
    .execute(&mut *tx)
    .await?;
    tx.commit().await.map_err(|_| AppError::PaymentUnknown)
}

pub async fn reconcile(pool: &PgPool) -> Result<(), AppError> {
    pending(pool, false).await
}

pub async fn pending(pool: &PgPool, background: bool) -> Result<(), AppError> {
    let events: Vec<Uuid> = sqlx::query_scalar(
        "SELECT n.id FROM mock.notifications n
 JOIN market.orders o ON o.id=n.order_id WHERE n.id=n.receipt AND n.status='paid'
 AND (NOT $2 OR n.received_at < now()-interval '10 seconds')
 AND o.license=$1 AND NOT EXISTS(SELECT FROM market.settlements WHERE order_id=o.id)",
    )
    .bind(LICENSE)
    .bind(background)
    .fetch_all(pool)
    .await?;
    for event in events {
        if let Err(error) = apply(pool, event).await {
            if !background {
                return Err(error);
            }
            eprintln!("Mock: не удалось восстановить заказ, повтор при следующей сверке");
        }
    }
    Ok(())
}
