use sqlx::PgPool;
use uuid::Uuid;

pub async fn recover(pool: &PgPool) -> Result<(), nexus_money::finance::ledger::Error> {
    let ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM money.payouts WHERE state='pending' ORDER BY id")
            .fetch_all(pool)
            .await?;
    for id in ids {
        nexus_money::finance::reconcile::reconcile(pool, id).await?;
    }
    Ok(())
}
