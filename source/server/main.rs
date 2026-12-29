mod accounts;
mod app;
mod config;
mod error;
mod profiles;
mod shell;

use std::time::Duration;

use anyhow::{Context, Result, ensure};
use sqlx::{
    PgPool,
    migrate::{Migrate, Migrator},
    postgres::PgPoolOptions,
};
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

static MIGRATIONS: Migrator = sqlx::migrate!("./server/migrations");

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("nexus_hub=info")),
        )
        .init();
    let args: Vec<_> = std::env::args().skip(1).collect();
    if matches!(args.as_slice(), [arg] if arg == "--help" || arg == "-h") {
        println!(
            "NEXUS HUB\n  serve    Start the web server (default)\n  migrate Apply PostgreSQL migrations"
        );
        return Ok(());
    }

    let command = args.first().map_or("serve", String::as_str);
    ensure!(
        args.len() <= 1 && matches!(command, "serve" | "migrate"),
        "expected serve, migrate or --help"
    );
    let settings = config::Settings::load()?;
    let database_url = config::database_url()?;
    let pool = PgPoolOptions::new()
        .max_connections(settings.database_connections)
        .acquire_timeout(Duration::from_secs(4))
        .connect(&database_url)
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "could not connect to PostgreSQL; check DATABASE_URL and the database service"
            )
        })?;

    if command == "migrate" {
        MIGRATIONS
            .run(&pool)
            .await
            .context("database migration failed")?;
        println!("Database migrations applied");
        return Ok(());
    }

    check_schema(&pool).await?;
    let passwords = accounts::Passwords::new(settings.password_workers).await?;
    let listener = TcpListener::bind(settings.listen)
        .await
        .with_context(|| format!("could not listen on {}", settings.listen))?;
    tracing::info!(address = %listener.local_addr()?, "NEXUS HUB ready");
    let cleanup = tokio::spawn(clean_expired_sessions(pool.clone()));
    let result = axum::serve(
        listener,
        app::router(app::App {
            pool,
            passwords,
            secure_cookies: settings.secure_cookies,
        }),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await;
    cleanup.abort();
    result.context("HTTP server stopped unexpectedly")
}

async fn check_schema(pool: &PgPool) -> Result<()> {
    let mut connection = pool
        .acquire()
        .await
        .context("database schema is unavailable")?;
    connection
        .dirty_version()
        .await
        .context("run the startup script with migrate")?
        .map_or(Ok(()), |version| {
            anyhow::bail!("migration {version} is dirty; inspect the database before serving")
        })?;
    let applied = connection
        .list_applied_migrations()
        .await
        .context("run the startup script with migrate")?;
    let expected = MIGRATIONS.iter();
    ensure!(
        expected.len() == applied.len()
            && expected.zip(applied).all(|(expected, applied)| {
                applied.version == expected.version && applied.checksum == expected.checksum
            }),
        "database schema differs from this build; inspect it or run the startup script with migrate"
    );
    Ok(())
}

async fn clean_expired_sessions(pool: PgPool) {
    let mut interval = tokio::time::interval(Duration::from_secs(3600));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        if accounts::remove_expired(&pool).await.is_err() {
            tracing::warn!("expired session cleanup could not reach PostgreSQL");
        }
    }
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            tokio::select! {
                _ = signal.recv() => {},
                _ = tokio::signal::ctrl_c() => {},
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
