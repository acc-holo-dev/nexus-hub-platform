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
    if std::env::var_os("NEXUS_TEST_REVIEW").is_some() {
        let mut transaction = pool.begin().await.unwrap();
        let detected: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM market.antivirus_events
             WHERE source='catalog' AND verdict='found' AND engine_database IS NOT NULL)",
        )
        .fetch_one(&mut *transaction)
        .await
        .unwrap();
        assert!(detected);
        sqlx::raw_sql(r#"
            DO $$
            DECLARE
                hit bigint;
            BEGIN
                SELECT event_id INTO STRICT hit FROM market.antivirus_events
                WHERE source='catalog' AND verdict='found' ORDER BY event_id DESC LIMIT 1;
                BEGIN
                    PERFORM market.review_false_positive(hit, 'same revision must fail');
                    RAISE EXCEPTION 'accepted stale evidence';
                EXCEPTION WHEN no_data_found THEN NULL;
                END;
                INSERT INTO market.antivirus_events(version_id,sha256,source,verdict,engine_database)
                SELECT version_id,sha256,'catalog','clean','ClamAV 1.4.0/12346/test'
                FROM market.antivirus_events WHERE event_id=hit;
                PERFORM market.review_false_positive(hit, 'verified test false positive');
                UPDATE market.antivirus_events SET checked_at=now()-interval '91 days';
                IF market.prune_antivirus_history() < 1 OR NOT EXISTS
                    (SELECT FROM market.antivirus_reviews WHERE detection=hit)
                THEN RAISE EXCEPTION 'retention failure'; END IF;
            END;
            $$;
            "#)
            .execute(&mut *transaction)
            .await
            .unwrap();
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
