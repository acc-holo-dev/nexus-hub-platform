use std::time::Duration;

use nexus_market::resources::{Archive, Resources};
use nexus_people::identity::{Identity, IdentityError, Login};
use sqlx::postgres::PgPoolOptions;

#[tokio::test]
async fn session_revocation_and_resource_change_are_serialized() {
    let url = match std::env::var("NEXUS_TEST_DATABASE_URL") {
        Ok(url) => url,
        Err(_) => {
            eprintln!("Нет NEXUS_TEST_DATABASE_URL — интеграционный тест пропущен.");
            return;
        }
    };
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&url)
        .await
        .unwrap();
    let identity = Identity::new(pool.clone()).unwrap();
    let pending = identity
        .register(
            "txcheck",
            "txcheck@example.test",
            "длинный пароль для теста".to_owned(),
        )
        .await
        .unwrap();
    let token = pending.token.encoded();
    pending.commit().await.unwrap();
    identity
        .confirm_email(&nexus_people::identity::Token::parse(&token).unwrap())
        .await
        .unwrap();

    let first = identity
        .login("txcheck", "длинный пароль для теста".to_owned())
        .await
        .unwrap();
    let second = identity
        .login("txcheck", "длинный пароль для теста".to_owned())
        .await
        .unwrap();
    let Login::Session(first) = first else {
        panic!("Ожидается сеанс")
    };
    let Login::Session(second) = second else {
        panic!("Ожидается сеанс")
    };
    let first = identity.principal(&first).await.unwrap().unwrap();
    let second = identity.principal(&second).await.unwrap().unwrap();

    let mut transaction = pool.begin().await.unwrap();
    first.lock(&mut transaction).await.unwrap();
    let mut revoke = tokio::spawn({
        let identity = identity.clone();
        let second = second.clone();
        let target = first.session_id;
        async move { identity.revoke(&second, target).await }
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(250), &mut revoke)
            .await
            .is_err()
    );
    let market = Resources::new(pool.clone());
    let id = market
        .create(
            &mut transaction,
            first.account_id(),
            "Сериализация",
            "Проверка",
        )
        .await
        .unwrap();
    transaction.commit().await.unwrap();
    revoke.await.unwrap().unwrap();

    let mut stale = pool.begin().await.unwrap();
    assert!(matches!(
        first.lock(&mut stale).await,
        Err(IdentityError::SessionExpired)
    ));
    stale.rollback().await.unwrap();
    assert!(market.draft(first.account_id(), id).await.is_ok());

    // Один недоступный объект получает отсрочку и не перекрывает другую проверку.
    let mut add = pool.begin().await.unwrap();
    second.lock(&mut add).await.unwrap();
    let another = market
        .create(&mut add, second.account_id(), "Вторая запись", "")
        .await
        .unwrap();
    let blocked = Archive {
        id: uuid::Uuid::now_v7(),
        size_bytes: 10,
        sha256: vec![1; 32],
    };
    let ready = Archive {
        id: uuid::Uuid::now_v7(),
        size_bytes: 10,
        sha256: vec![2; 32],
    };
    market
        .enqueue(&mut add, second.account_id(), id, &blocked)
        .await
        .unwrap();
    market
        .enqueue(&mut add, second.account_id(), another, &ready)
        .await
        .unwrap();
    add.commit().await.unwrap();
    let first_claim = market.claim_scan().await.unwrap().unwrap();
    assert_eq!(first_claim.archive.id, blocked.id);
    first_claim.retry().await.unwrap();
    let other_claim = market.claim_scan().await.unwrap().unwrap();
    assert_eq!(other_claim.archive.id, ready.id);
    other_claim
        .finish(Err("Неверный тестовый архив"))
        .await
        .unwrap();
    assert!(market.claim_scan().await.unwrap().is_none());
    sqlx::query("UPDATE market.versions SET scan_retry_at = now() WHERE id = $1")
        .bind(blocked.id)
        .execute(&pool)
        .await
        .unwrap();
    let retried = market.claim_scan().await.unwrap().unwrap();
    assert_eq!(retried.archive.id, blocked.id);
    retried.finish(Ok(())).await.unwrap();

    // Оба загрузчика видят квоту под общей блокировкой. Последний байт нельзя
    // зарезервировать дважды, даже когда сеансы разные.
    sqlx::query("UPDATE ops.storage_limits SET max_owner_bytes = 25 WHERE singleton")
        .execute(&pool)
        .await
        .unwrap();
    let Login::Session(third_token) = identity
        .login("txcheck", "длинный пароль для теста".to_owned())
        .await
        .unwrap()
    else {
        panic!("Ожидается сеанс")
    };
    let third = identity.principal(&third_token).await.unwrap().unwrap();
    let mut add = pool.begin().await.unwrap();
    second.lock(&mut add).await.unwrap();
    let product = market
        .create(&mut add, second.account_id(), "Гонка квот", "")
        .await
        .unwrap();
    market
        .reserve_capacity(&mut add, second.account_id(), 5)
        .await
        .unwrap();

    let mut concurrent = tokio::spawn({
        let pool = pool.clone();
        let market = market.clone();
        async move {
            let mut transaction = pool.begin().await.unwrap();
            third.lock(&mut transaction).await.unwrap();
            market
                .reserve_capacity(&mut transaction, third.account_id(), 5)
                .await
        }
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(250), &mut concurrent)
            .await
            .is_err()
    );
    let last = Archive {
        id: uuid::Uuid::now_v7(),
        size_bytes: 5,
        sha256: vec![3; 32],
    };
    market
        .enqueue(&mut add, second.account_id(), product, &last)
        .await
        .unwrap();
    add.commit().await.unwrap();
    assert!(matches!(
        concurrent.await.unwrap(),
        Err(nexus_market::resources::Error::Quota)
    ));
    let cleanup = market.claim_scan().await.unwrap().unwrap();
    assert_eq!(cleanup.archive.id, last.id);
    cleanup.finish(Err("Временная запись теста")).await.unwrap();

    // Сверка держит ту же блокировку, что и запись нового архива.
    let mut audit = pool.begin().await.unwrap();
    let references = market.audit_archives(&mut audit).await.unwrap();
    assert!(
        references
            .iter()
            .any(|archive| archive.id == last.id && archive.size_bytes == 5)
    );
    let mut writer = tokio::spawn({
        let pool = pool.clone();
        let market = market.clone();
        let owner = second.account_id();
        async move {
            let mut transaction = pool.begin().await.unwrap();
            market.reserve_capacity(&mut transaction, owner, 1).await
        }
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(250), &mut writer)
            .await
            .is_err()
    );
    audit.rollback().await.unwrap();
    assert!(matches!(
        writer.await.unwrap(),
        Err(nexus_market::resources::Error::Quota)
    ));
    let mut isolation = pool.begin().await.unwrap();
    assert!(
        !market
            .lock_unregistered(&mut isolation, last.id)
            .await
            .unwrap()
    );
    assert!(
        market
            .lock_unregistered(&mut isolation, uuid::Uuid::now_v7())
            .await
            .unwrap()
    );
    let mut writer = tokio::spawn({
        let pool = pool.clone();
        let market = market.clone();
        let owner = second.account_id();
        async move {
            let mut transaction = pool.begin().await.unwrap();
            market.reserve_capacity(&mut transaction, owner, 1).await
        }
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(250), &mut writer)
            .await
            .is_err()
    );
    isolation.rollback().await.unwrap();
    assert!(matches!(
        writer.await.unwrap(),
        Err(nexus_market::resources::Error::Quota)
    ));
    sqlx::query("UPDATE ops.storage_limits SET max_owner_bytes = 134217728 WHERE singleton")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
}
