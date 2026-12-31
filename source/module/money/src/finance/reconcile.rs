use super::{
    ledger::{Effect, Error},
    payouts::movement,
};
use sqlx::PgPool;
use uuid::Uuid;

// Только чтение факта Mock. Повторная отправка здесь отсутствует.
pub async fn reconcile(pool: &PgPool, id: Uuid) -> Result<(), Error> {
    let mut tx = pool.begin().await?;
    let row:Option<(Uuid,i64,Uuid,Uuid,String)>=sqlx::query_as("SELECT p.seller,p.amount,p.reserved,p.released,t.outcome
 FROM money.payouts p JOIN mock.transfers t ON t.id=p.id AND t.order_id=p.order_id AND t.destination=p.destination
 AND t.amount=p.amount AND t.currency='RUB' WHERE p.id=$1 AND p.state='pending' FOR UPDATE OF p")
 .bind(id).fetch_optional(&mut *tx).await?;
    let Some((seller, value, reserved, released, status)) = row else {
        return Ok(());
    };
    let (state, journal) = match status.as_str() {
        "paid" => (
            "paid",
            Some(movement(&mut tx, id, seller, value, Effect::Transfer).await?),
        ),
        "declined" => {
            for (original, reason) in [(reserved, "release reserve"), (released, "restore hold")] {
                movement(
                    &mut tx,
                    id,
                    seller,
                    value,
                    Effect::Reversal {
                        original,
                        actor: seller,
                        reason,
                    },
                )
                .await?;
            }
            ("declined", None)
        }
        _ => ("review", None),
    };
    sqlx::query("UPDATE money.payouts SET state=$2,completed=$3 WHERE id=$1")
        .bind(id)
        .bind(state)
        .bind(journal)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}
