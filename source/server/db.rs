use std::{env, str::FromStr, time::Duration};

use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};

const SCHEMA: &str = include_str!("../database/schema.sql");

pub async fn open() -> Result<PgPool, String> {
    let (pool, version) = connect().await?;
    sqlx::raw_sql(SCHEMA).execute(&pool).await.map_err(|error| {
        // Не возвращаем DSN, тексты запросов и параметры соединения.
        let code = error.as_database_error().and_then(|db| db.code());
        match code.as_deref() {
            Some("NH001") => "PostgreSQL: несовместимая история прежней установки. Проверьте копию базы на предыдущей версии.",
            Some("NH002" | "42P01" | "42703" | "3F000") => "PostgreSQL: неполная схема. Сверьте schema.sql и резервную копию.",
            Some("55P03") => "PostgreSQL: схема занята. Повторите запуск.",
            _ => "PostgreSQL: не удалось проверить schema.sql. Проверьте схему и права владельца базы.",
        }.to_owned()
    })?;
    println!("PostgreSQL {}, схема готова", version / 10_000);
    Ok(pool)
}

/// Подключение для диагностики не меняет схему.
pub async fn connect() -> Result<(PgPool, i32), String> {
    let connection = env::var("NEXUS_DATABASE_URL")
        .map_err(|_| "Задайте NEXUS_DATABASE_URL для локальной PostgreSQL.".to_owned())?;
    if !(connection.starts_with("postgres://") || connection.starts_with("postgresql://")) {
        return Err("NEXUS_DATABASE_URL должен быть URL PostgreSQL.".to_owned());
    }
    let options = PgConnectOptions::from_str(&connection)
        .map_err(|_| "Некорректный NEXUS_DATABASE_URL.".to_owned())?;
    if !matches!(
        options.get_host(),
        "127.0.0.1" | "localhost" | "::1" | "[::1]"
    ) {
        return Err("Локальный сценарий требует PostgreSQL на loopback.".to_owned());
    }
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .acquire_timeout(Duration::from_secs(5))
        .connect_with(options)
        .await
        .map_err(|_| {
            "PostgreSQL недоступна. Проверьте службу, порт, имя базы и права учётной записи."
                .to_owned()
        })?;

    let version: i32 = sqlx::query_scalar("SELECT current_setting('server_version_num')::integer")
        .fetch_one(&pool)
        .await
        .map_err(|_| "Не удалось проверить версию PostgreSQL.".to_owned())?;
    if version < 160_000 {
        return Err("Требуется PostgreSQL 16 или новее.".to_owned());
    }
    Ok((pool, version))
}
