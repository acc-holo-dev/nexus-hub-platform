mod app;
mod db;
mod http;
mod mailbox;
mod view;

use std::{env, error::Error, net::SocketAddr, path::PathBuf};

use nexus_people::identity::Identity;
use tokio::net::TcpListener;

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("NEXUS HUB · {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [arg] if matches!(arg.as_str(), "--help" | "-h") => {
            println!(
                "NEXUS HUB\nUsage: nexus-hub [serve | migrate | --help]\n\
                 NEXUS_DATABASE_URL: local PostgreSQL connection URL\n\
                 NEXUS_LISTEN: loopback IP and port (default: 127.0.0.1:8080)\n\
                 NEXUS_MAILBOX_DIR: local development inbox (required for serve)"
            );
            return Ok(());
        }
        [arg] if arg == "migrate" => {
            db::open().await?.close().await;
            println!("Миграции PostgreSQL применены.");
            return Ok(());
        }
        [] => {}
        [arg] if arg == "serve" => {}
        _ => return Err("Usage: nexus-hub [serve | migrate | --help]".into()),
    }

    let address: SocketAddr = match env::var("NEXUS_LISTEN") {
        Ok(value) => value
            .parse()
            .map_err(|_| "NEXUS_LISTEN должен содержать IP и порт.")?,
        Err(env::VarError::NotPresent) => SocketAddr::from(([127, 0, 0, 1], 8080)),
        Err(error) => return Err(error.into()),
    };
    if !address.ip().is_loopback() {
        return Err(
            "Локальная регистрация доступна только на loopback (127.0.0.1 или ::1).".into(),
        );
    }
    let mailbox = env::var_os("NEXUS_MAILBOX_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or("Задайте NEXUS_MAILBOX_DIR абсолютным путём к локальному почтовому ящику.")?;
    let mailbox = mailbox::Mailbox::open(mailbox)?;
    let pool = db::open().await?;
    let people =
        Identity::new(pool.clone()).map_err(|_| "Не удалось инициализировать защиту паролей.")?;
    let listener = TcpListener::bind(address)
        .await
        .map_err(|error| format!("Не удалось открыть {address}: {error}"))?;
    let address = listener.local_addr()?;
    let authority = if address.port() == 80 {
        match address.ip() {
            std::net::IpAddr::V4(ip) => ip.to_string(),
            std::net::IpAddr::V6(ip) => format!("[{ip}]"),
        }
    } else {
        address.to_string()
    };
    let origin = format!("http://{authority}");
    println!("NEXUS HUB listening on {origin}");
    axum::serve(
        listener,
        app::router(
            app::App {
                people,
                pool: pool.clone(),
                mailbox,
                origin,
            },
            authority,
        ),
    )
    .with_graceful_shutdown(shutdown())
    .await?;
    pool.close().await;
    Ok(())
}

async fn shutdown() {
    #[cfg(unix)]
    if let Ok(mut terminate) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {
            _ = terminate.recv() => {},
            _ = tokio::signal::ctrl_c() => {},
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}
