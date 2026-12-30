use sqlx::postgres::PgPoolOptions;

#[tokio::test]
async fn set_owner_file_limit_for_publication_scenario() {
    let Ok(url) = std::env::var("NEXUS_TEST_DATABASE_URL") else {
        eprintln!("Нет параметров тестовой базы.");
        return;
    };
    let pool = PgPoolOptions::new()
        .max_connections(3)
        .connect(&url)
        .await
        .unwrap();
    let (database, user, address): (String, String, Option<String>) = sqlx::query_as(
        "SELECT current_database()::text, current_user::text, host(inet_server_addr())",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(database, "nexus", "Ожидается временная тестовая база");
    assert_eq!(user, "nexus_test", "Ожидается тестовый пользователь");
    assert_eq!(
        address.as_deref(),
        Some("127.0.0.1"),
        "Ожидается локальная база"
    );
    if std::env::var_os("NEXUS_TEST_CATALOG_LOCK").is_some() {
        let resources = nexus_market::resources::Resources::new(pool.clone());
        let (archive, guard) = resources.due_archive().await.unwrap().unwrap();
        assert!(resources.due_archive().await.unwrap().is_none());
        guard.rollback().await.unwrap();
        let (retry, guard) = resources.due_archive().await.unwrap().unwrap();
        assert_eq!(archive.id, retry.id);
        guard.rollback().await.unwrap();
        return;
    }
    if std::env::var_os("NEXUS_TEST_REVERT_QUOTA").is_some() {
        let mut transaction = pool.begin().await.unwrap();
        let detected: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM market.antivirus_events
             WHERE source='catalog' AND verdict='found' AND engine_database IS NOT NULL)",
        )
        .fetch_one(&mut *transaction)
        .await
        .unwrap();
        assert!(detected);
        sqlx::raw_sql(include_str!("review.sql"))
            .execute(&mut *transaction)
            .await
            .unwrap();
        sqlx::query("DROP TABLE market.antivirus_events")
            .execute(&mut *transaction)
            .await
            .unwrap();
        sqlx::query("DELETE FROM _sqlx_migrations WHERE version = 5")
            .execute(&mut *transaction)
            .await
            .unwrap();
        sqlx::query("DROP TABLE ops.storage_limits")
            .execute(&mut *transaction)
            .await
            .unwrap();
        let removed = sqlx::query("DELETE FROM _sqlx_migrations WHERE version = 4")
            .execute(&mut *transaction)
            .await
            .unwrap();
        assert_eq!(removed.rows_affected(), 1);
        transaction.commit().await.unwrap();
        pool.close().await;
        return;
    }
    let Ok(limit) = std::env::var("NEXUS_TEST_QUOTA_MAX_FILES") else {
        eprintln!("Нет параметра тестового лимита.");
        return;
    };
    let limit: i64 = limit.parse().expect("Некорректный тестовый лимит");
    assert!(limit > 0);
    let result = sqlx::query("UPDATE ops.storage_limits SET max_owner_files = $1 WHERE singleton")
        .bind(limit)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(result.rows_affected(), 1);
    pool.close().await;
}
