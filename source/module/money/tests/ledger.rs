use nexus_foundation::money::Rub;
use nexus_money::finance::ledger::{Effect, Error, Line, Side, discrepancies, post};
use sqlx::{PgPool, postgres::PgPoolOptions};
use uuid::Uuid;

fn rub(n: i64) -> Rub {
    Rub::from_minor(n, "RUB").unwrap()
}

fn line(account: Uuid, side: Side, amount: Rub) -> Line {
    Line {
        account,
        side,
        amount,
    }
}

async fn account(pool: &PgPool, owner: &str, bucket: &str, side: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO money.accounts(id,owner_kind,owner_id,currency,bucket,origin,normal_side)
     VALUES(gen_random_uuid(),$1,gen_random_uuid(),'RUB',$2,'mock',$3) RETURNING id",
    )
    .bind(owner)
    .bind(bucket)
    .bind(side)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn record(
    pool: &PgPool,
    key: &str,
    effect: Effect<'_>,
    lines: &[Line],
) -> Result<Uuid, Error> {
    let mut tx = pool.begin().await?;
    let id = post(&mut tx, key, effect, lines).await?;
    tx.commit().await?;
    Ok(id)
}

async fn balance(pool: &PgPool, account: Uuid) -> (i64, i64) {
    sqlx::query_as("SELECT amount_minor,revision FROM money.balance_snapshots WHERE account_id=$1")
        .bind(account)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn pending(pool: &PgPool) -> (sqlx::Transaction<'static, sqlx::Postgres>, Uuid) {
    let mut tx = pool.begin().await.unwrap();
    let id = sqlx::query_scalar(
        "INSERT INTO money.journal(id,currency,effect_kind,effect_key,length)
        VALUES(gen_random_uuid(),'RUB','mock_fee',gen_random_uuid()::text,2) RETURNING id",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    (tx, id)
}

fn code(error: &sqlx::Error) -> String {
    error
        .as_database_error()
        .unwrap()
        .code()
        .unwrap()
        .into_owned()
}

#[tokio::test]
#[ignore = "отдельная временная PostgreSQL из native_accounts.py"]
async fn mock_ledger() {
    use Side::{Credit, Debit};
    let url = std::env::var("NEXUS_TEST_DATABASE_URL").unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(6)
        .connect(&url)
        .await
        .unwrap();
    let provider = account(&pool, "provider", "settlement", "debit").await;
    let seller = account(&pool, "seller", "hold", "credit").await;
    let commission = account(&pool, "platform", "commission", "credit").await;
    let expense = account(&pool, "platform", "acquiring", "debit").await;
    let total = rub(100_000);
    let fee = total.fee(1000).unwrap();
    let sale = [
        line(provider, Debit, total),
        line(seller, Credit, total.checked_sub(fee).unwrap()),
        line(commission, Credit, fee),
    ];
    let mut reversed = sale;
    reversed.reverse();
    let key = Uuid::now_v7().to_string();
    let (a, b) = tokio::join!(
        record(&pool, &key, Effect::Sale, &sale),
        record(&pool, &key, Effect::Sale, &reversed)
    );
    let sale_id = a.unwrap();
    assert_eq!(b.unwrap(), sale_id);
    assert_eq!(balance(&pool, provider).await, (100_000, 1));
    assert_eq!(balance(&pool, seller).await, (90_000, 1));
    assert_eq!(balance(&pool, commission).await, (10_000, 1));
    let acquiring = total.fee(366).unwrap();
    let cost = [
        line(expense, Debit, acquiring),
        line(provider, Credit, acquiring),
    ];
    record(&pool, &key, Effect::Fee, &cost).await.unwrap();
    assert_eq!(balance(&pool, expense).await, (3_660, 1));
    assert_eq!(balance(&pool, provider).await, (96_340, 2));
    assert!(matches!(
        record(&pool, &key, Effect::Sale, &cost).await,
        Err(Error::Conflict)
    ));

    let Err(Error::Database(err)) = record(&pool, "wrong-direction", Effect::Sale, &cost).await
    else {
        panic!("expected bucket refusal")
    };
    assert_eq!(code(&err), "NH105");
    let mut tx = pool.begin().await.unwrap();
    post(&mut tx, "rolled-back", Effect::Fee, &cost)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(balance(&pool, provider).await, (96_340, 2));
    let mut invalid = sale;
    invalid[1].amount = rub(0);
    assert!(matches!(
        record(&pool, "zero", Effect::Sale, &invalid).await,
        Err(Error::Invalid)
    ));
    let too_much = [
        line(expense, Debit, rub(96_341)),
        line(provider, Credit, rub(96_341)),
    ];
    assert!(matches!(
        record(&pool, "negative", Effect::Fee, &too_much).await,
        Err(Error::Database(_))
    ));
    assert_eq!(balance(&pool, expense).await, (3_660, 1));

    // Проверяем отложенное ограничение напрямую, без предварительной проверки Rust.
    for empty in [true, false] {
        let (mut tx, id) = pending(&pool).await;
        if !empty {
            sqlx::query(
                "INSERT INTO money.postings VALUES
                ($1,1,$2,'RUB','debit',5),($1,2,$3,'RUB','credit',4)",
            )
            .bind(id)
            .bind(expense)
            .bind(provider)
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        assert_eq!(code(&tx.commit().await.unwrap_err()), "NH103");
    }
    for (currency, amount) in [("USD", 1), ("RUB", -1), ("RUB", 0)] {
        let (mut tx, id) = pending(&pool).await;
        let err = sqlx::query("INSERT INTO money.postings VALUES($1,1,$2,$3,'credit',$4)")
            .bind(id)
            .bind(provider)
            .bind(currency)
            .bind(amount as i64)
            .execute(&mut *tx)
            .await
            .unwrap_err();
        assert!(matches!(code(&err).as_str(), "23503" | "23514"));
        tx.rollback().await.unwrap();
    }
    for statement in [
        "UPDATE money.postings SET amount_minor=1 WHERE false",
        "DELETE FROM money.journal WHERE false",
        "UPDATE money.balance_snapshots SET amount_minor=1 WHERE false",
    ] {
        assert_eq!(
            code(&sqlx::query(statement).execute(&pool).await.unwrap_err()),
            "NH101"
        );
    }
    let late = sqlx::query("INSERT INTO money.postings VALUES($1,4,$2,'RUB','debit',5)")
        .bind(sale_id)
        .bind(expense)
        .execute(&pool)
        .await
        .unwrap_err();
    assert_eq!(code(&late), "NH102");
    let overflow = [
        line(provider, Debit, rub(i64::MAX)),
        line(seller, Credit, rub(i64::MAX)),
    ];
    let Err(Error::Database(error)) = record(&pool, "overflow", Effect::Sale, &overflow).await
    else {
        panic!("expected overflow")
    };
    assert_eq!(code(&error), "22003");

    let actor = Uuid::now_v7();
    let correction = || Effect::Reversal {
        original: sale_id,
        actor,
        reason: "Исправление тестовой продажи",
    };
    let undo = [
        line(provider, Credit, rub(40_000)),
        line(seller, Debit, rub(36_000)),
        line(commission, Debit, rub(4_000)),
    ];
    let first = record(&pool, "part-one", correction(), &undo)
        .await
        .unwrap();
    assert_eq!(
        record(&pool, "part-one", correction(), &undo)
            .await
            .unwrap(),
        first
    );
    let (a, b) = tokio::join!(
        record(&pool, "part-two", correction(), &undo),
        record(&pool, "part-three", correction(), &undo)
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let Error::Database(err) = a.err().or(b.err()).unwrap() else {
        panic!("expected reversal refusal")
    };
    assert_eq!(code(&err), "NH104");
    assert_eq!(balance(&pool, seller).await, (18_000, 3));
    assert_eq!(balance(&pool, commission).await, (2_000, 3));
    assert_eq!(balance(&pool, provider).await, (16_340, 4));
    let mut tx = pool.begin().await.unwrap();
    assert!(discrepancies(&mut tx).await.unwrap().is_empty());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM money.journal")
            .fetch_one(&mut *tx)
            .await
            .unwrap(),
        4
    );
    tx.rollback().await.unwrap();
    pool.close().await;
}
