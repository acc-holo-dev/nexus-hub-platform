mod antivirus;
mod app;
mod db;
mod flows;
mod http;
mod jobs;
mod mailbox;
mod payments;
mod storage;
mod view;

use std::{env, error::Error, net::SocketAddr, path::PathBuf};

use nexus_market::resources::Resources;
use nexus_people::identity::Identity;
use tokio::net::TcpListener;
use uuid::Uuid;

fn main() {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() == 1
        && let Some(mode) = args[0].to_str()
        && let Some(result) = jobs::scan::dispatch(mode)
    {
        if let Err(error) = result {
            if mode.ends_with("-probe") {
                eprintln!("Sandbox probe {error}");
            }
            std::process::exit(1);
        }
        return;
    }
    runtime_main();
}

#[tokio::main]
async fn runtime_main() {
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
                "NEXUS HUB\nUsage: nexus-hub [serve | schema | moderator grant/revoke LOGIN | admin-owner grant/revoke LOGIN | storage audit [--strict] | storage isolate UUID DIR | --help]\n\
                 NEXUS_DATABASE_URL: local PostgreSQL connection URL\n\
                 NEXUS_LISTEN: loopback IP and port (default: 127.0.0.1:8080)\n\
                 NEXUS_MAILBOX_DIR: local development inbox (required for serve)\nNEXUS_STORAGE_DIR: optional private resource directory\nNEXUS_ANTIVIRUS_POLICY: local-structural (default) or required (set NEXUS_CLAMD_ADDR to loopback IP:port)\nNEXUS_PAYMENTS: off (default) or mock with NEXUS_ENV=test\nNEXUS_NOTIFICATION_SMTP: off (default), starttls or test; see doc/local-run.md"
            );
            return Ok(());
        }
        [arg] if matches!(arg.as_str(), "schema" | "migrate") => {
            db::open().await?.close().await;
            return Ok(());
        }
        [command, action] if command == "storage" && action == "audit" => {
            audit_storage(false).await?;
            return Ok(());
        }
        [command, action, flag]
            if command == "storage" && action == "audit" && flag == "--strict" =>
        {
            audit_storage(true).await?;
            return Ok(());
        }
        [command, action, id, directory] if command == "storage" && action == "isolate" => {
            isolate_orphan(id, directory).await?;
            return Ok(());
        }
        [command, action, username]
            if matches!(command.as_str(), "moderator" | "admin-owner")
                && matches!(action.as_str(), "grant" | "revoke") =>
        {
            use nexus_people::admin::{self, ChangeError, Role};
            let pool = db::open().await?;
            let role = if command == "admin-owner" {
                Role::Owner
            } else {
                Role::Moderator
            };
            admin::bootstrap(&pool, username, role, action == "grant")
                .await
                .map_err(|error| match error {
                    ChangeError::Missing => "Подтверждённый аккаунт не найден.",
                    _ => "Не удалось изменить права.",
                })?;
            pool.close().await;
            println!("Права обновлены.");
            return Ok(());
        }
        [] => {}
        [arg] if arg == "serve" => {}
        _ => {
            return Err(
                "Usage: nexus-hub [serve | schema | moderator grant/revoke LOGIN | admin-owner grant/revoke LOGIN | storage audit [--strict] | storage isolate UUID DIR | --help]".into(),
            );
        }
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
    // Этот режим допустим только на loopback. Нельзя молча понизить
    // обязательную проверку до структурного разбора даже для старых версий.
    match env::var("NEXUS_ANTIVIRUS_POLICY") {
        Err(env::VarError::NotPresent) => {}
        Ok(policy) if policy == "local-structural" => {}
        Ok(policy) if policy == "required" => {
            antivirus::initialize().await.map_err(
                |_| "NEXUS_ANTIVIRUS_POLICY=required: проверьте NEXUS_CLAMD_ADDR и базы ClamAV.",
            )?;
        }
        _ => return Err("Неизвестный режим NEXUS_ANTIVIRUS_POLICY.".into()),
    }
    let mailbox = env::var_os("NEXUS_MAILBOX_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or("Задайте NEXUS_MAILBOX_DIR абсолютным путём к локальному почтовому ящику.")?;
    let storage_path = match env::var_os("NEXUS_STORAGE_DIR") {
        Some(path) => {
            let path = PathBuf::from(path);
            if !path.is_absolute() {
                return Err("NEXUS_STORAGE_DIR должен быть абсолютным путём.".into());
            }
            path
        }
        None => mailbox.join("objects"),
    };
    let sender = jobs::notification_email::Sender::from_env()?;
    let mailbox = mailbox::Mailbox::open(mailbox)?;
    let storage = storage::Storage::open(storage_path)?;
    let pool = db::open().await?;
    let people =
        Identity::new(pool.clone()).map_err(|_| "Не удалось инициализировать защиту паролей.")?;
    let mock = payments::Mock::config(address)?;
    if mock.is_some() {
        jobs::reconcile::recover(&pool)
            .await
            .map_err(|_| "Не удалось сверить выплаты Mock")?;
        flows::complete_order::reconcile(&pool)
            .await
            .map_err(|_| "Не удалось сверить заказы Mock")?;
    }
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
    let resources = Resources::new(pool.clone());
    let (stop_scan, stop) = tokio::sync::watch::channel(false);
    let recovery = mock.is_some().then(|| {
        let db = pool.clone();
        let mut done = stop.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = done.changed() => break,
                    _ = tokio::time::sleep(std::time::Duration::from_secs(3)) => {
                        if flows::complete_order::pending(&db, true).await.is_err() {
                            eprintln!("Mock: сверка заказов временно недоступна");
                        }
                    }
                }
            }
        })
    });
    let catalog = tokio::spawn(antivirus::catalog(
        resources.clone(),
        storage.clone(),
        stop.clone(),
    ));
    let worker = tokio::spawn(jobs::scan::work(resources.clone(), storage.clone(), stop));
    let notification_email = sender.is_some();
    let (stop_email, email_shutdown) = tokio::sync::watch::channel(false);
    let mail_worker = sender.map(|sender| {
        tokio::spawn(jobs::notification_email::work(
            pool.clone(),
            sender,
            email_shutdown,
        ))
    });
    let (stop_streams, stream_shutdown) = tokio::sync::watch::channel(false);
    println!("NEXUS HUB listening on {origin}");
    let result = axum::serve(
        listener,
        app::router(
            app::App {
                mock,
                people,
                pool: pool.clone(),
                mailbox,
                notification_email,
                resources,
                storage: storage.clone(),
                origin,
                stream_shutdown,
            },
            authority,
        ),
    )
    .with_graceful_shutdown(async move {
        shutdown().await;
        let _ = stop_streams.send(true);
        let _ = stop_email.send(true);
    })
    .await;
    let _ = stop_scan.send(true);
    if let Some(task) = recovery {
        task.await?;
    }
    let worker_result = worker.await;
    let catalog_result = catalog.await;
    let transfer_result = storage.drain_transfers().await;
    let mail_result = match mail_worker {
        Some(task) => task.await,
        None => Ok(()),
    };
    pool.close().await;
    mail_result?;
    catalog_result?;
    worker_result?;
    transfer_result?;
    result?;
    Ok(())
}

async fn audit_storage(strict: bool) -> Result<(), Box<dyn Error>> {
    let path = storage_path_from_env()?;
    let storage = storage::Storage::open_existing(path)?;
    let (pool, _) = db::connect().await?;
    let mut transaction = pool.begin().await?;
    let references = Resources::new(pool.clone())
        .audit_archives(&mut transaction)
        .await
        .map_err(|_| "Не удалось прочитать реестр архивов или заблокировать квоты.")?;
    let report = storage.audit(references).await?;
    transaction.rollback().await?;
    pool.close().await;
    println!(
        "missing={} orphan={} size_mismatch={} unexpected={}",
        report.missing.len(),
        report.orphan.len(),
        report.size_mismatch.len(),
        report.unexpected
    );
    println!("hash_mismatch={}", report.hash_mismatch.len());
    let consistent = report.missing.is_empty()
        && report.orphan.is_empty()
        && report.size_mismatch.is_empty()
        && report.hash_mismatch.is_empty()
        && report.unexpected == 0;
    for id in report.missing {
        println!("missing {id}");
    }
    for id in report.orphan {
        println!("orphan {id}");
    }
    for id in report.size_mismatch {
        println!("size_mismatch {id}");
    }
    for id in report.hash_mismatch {
        println!("hash_mismatch {id}");
    }
    if strict && !consistent {
        return Err("Обнаружены расхождения в хранилище.".into());
    }
    Ok(())
}

fn storage_path_from_env() -> Result<PathBuf, Box<dyn Error>> {
    let path = match env::var_os("NEXUS_STORAGE_DIR") {
        Some(path) => PathBuf::from(path),
        None => env::var_os("NEXUS_MAILBOX_DIR")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or("Задайте абсолютный NEXUS_STORAGE_DIR или NEXUS_MAILBOX_DIR.")?
            .join("objects"),
    };
    if !path.is_absolute() {
        return Err("NEXUS_STORAGE_DIR должен быть абсолютным путём.".into());
    }
    Ok(path)
}

async fn isolate_orphan(id: &str, directory: &str) -> Result<(), Box<dyn Error>> {
    let id = Uuid::parse_str(id).map_err(|_| "Передайте UUID архивного объекта.")?;
    let directory = PathBuf::from(directory);
    if !directory.is_absolute() {
        return Err("Путь отдельного каталога должен быть абсолютным.".into());
    }
    let storage = storage::Storage::open_existing(storage_path_from_env()?)?;
    let staging = storage::Storage::open_existing(directory)?;
    let (pool, _) = db::connect().await?;
    let mut transaction = pool.begin().await?;
    let unregistered = Resources::new(pool.clone())
        .lock_unregistered(&mut transaction, id)
        .await
        .map_err(|_| "Не удалось прочитать реестр архивов или заблокировать квоты.")?;
    if !unregistered {
        return Err("Архив есть в реестре и не может быть перемещён.".into());
    }
    storage.isolate_unregistered(id, &staging)?;
    transaction.rollback().await?;
    pool.close().await;
    println!("isolated {id}");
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
