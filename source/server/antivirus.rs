use std::{net::SocketAddr, sync::OnceLock, time::Duration};

use nexus_market::resources::{Archive, Resources};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

static ADDRESS: OnceLock<SocketAddr> = OnceLock::new();
const LIMIT: Duration = Duration::from_secs(10);

pub async fn initialize() -> Result<(), ()> {
    let addr: SocketAddr = std::env::var("NEXUS_CLAMD_ADDR")
        .map_err(|_| ())?
        .parse()
        .map_err(|_| ())?;
    if !addr.ip().is_loopback() || addr.port() == 0 {
        return Err(());
    }
    ADDRESS.set(addr).map_err(|_| ())?;
    match inspect(addr, b"NEXUS startup check").await? {
        (true, _) => Ok(()),
        _ => Err(()),
    }
}

pub fn status() -> &'static str {
    if ADDRESS.get().is_some() {
        "clamav-no-detection"
    } else {
        "not-scanned"
    }
}

pub async fn scan(
    resources: &Resources,
    archive: &Archive,
    bytes: &[u8],
    source: &str,
) -> Result<(), ()> {
    let Some(&addr) = ADDRESS.get() else {
        return match resources.blocked(archive).await {
            Ok(false) => Ok(()),
            _ => Err(()),
        };
    };
    let (verdict, engine) = match inspect(addr, bytes).await {
        Ok((true, version)) => ("clean", Some(version)),
        Ok((false, version)) => ("found", Some(version)),
        Err(()) => ("error", None),
    };
    let blocked = resources
        .record_check(archive, source, verdict, engine.as_deref())
        .await
        .map_err(|_| ())?;
    if blocked || verdict != "clean" {
        return Err(());
    }
    Ok(())
}

pub async fn catalog(
    resources: Resources,
    storage: crate::storage::Storage,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    if ADDRESS.get().is_none() {
        return;
    }
    let idle = Duration::from_secs(2);
    let mut delay = idle;
    let mut batch = 0;
    while !*stop.borrow() {
        tokio::select! {
            _ = stop.changed() => return,
            _ = tokio::time::sleep(delay) => {}
        }
        delay = idle;
        let (archive, _guard) = match resources.due_archive().await {
            Ok(Some(archive)) => archive,
            Ok(None) => continue,
            Err(_) => {
                eprintln!("Не удалось прочитать очередь ClamAV.");
                continue;
            }
        };
        let result = match storage.read(&archive).await {
            Ok(bytes) => scan(&resources, &archive, &bytes, "catalog").await,
            Err(_) => {
                let _ = resources
                    .record_check(&archive, "catalog", "error", None)
                    .await;
                Err(())
            }
        };
        if result.is_err() {
            batch = 0;
            eprintln!("ClamAV: проверьте журнал версии {}", archive.id);
        } else if batch < 3 {
            batch += 1;
            delay = Duration::from_millis(100);
        } else {
            batch = 0;
        }
    }
}

async fn inspect(addr: SocketAddr, bytes: &[u8]) -> Result<(bool, String), ()> {
    timeout(LIMIT, async {
        let before = version(addr).await?;
        let mut socket = TcpStream::connect(addr).await.map_err(|_| ())?;
        socket.write_all(b"zINSTREAM\0").await.map_err(|_| ())?;
        for chunk in bytes.chunks(65536) {
            socket.write_u32(chunk.len() as u32).await.map_err(|_| ())?;
            socket.write_all(chunk).await.map_err(|_| ())?;
        }
        socket.write_u32(0).await.map_err(|_| ())?;
        let response = reply(socket).await?;
        let clean = response == "stream: OK";
        if !(clean || response.starts_with("stream: ") && response.ends_with(" FOUND")) {
            return Err(());
        }
        if before != version(addr).await? {
            return Err(());
        }
        Ok((clean, before))
    })
    .await
    .map_err(|_| ())?
}

// clamd работает в UTC. VERSION содержит дату сборки загруженной базы в asctime.
async fn version(addr: SocketAddr) -> Result<String, ()> {
    let mut socket = TcpStream::connect(addr).await.map_err(|_| ())?;
    socket.write_all(b"zVERSION\0").await.map_err(|_| ())?;
    let value = reply(socket).await?;
    let mut fields = value.strip_prefix("ClamAV ").ok_or(())?.split('/');
    let engine = fields.next().ok_or(())?;
    let revision = fields.next().ok_or(())?.parse::<u64>().map_err(|_| ())?;
    let date = httpdate::parse_http_date(fields.next().ok_or(())?).map_err(|_| ())?;
    if engine.is_empty()
        || revision == 0
        || fields.next().is_some()
        || date.elapsed().map_err(|_| ())? > Duration::from_secs(48 * 3600)
    {
        return Err(());
    }
    Ok(value)
}

async fn reply(socket: TcpStream) -> Result<String, ()> {
    let mut bytes = Vec::new();
    socket
        .take(1025)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| ())?;
    if bytes.len() > 1024 || bytes.pop() != Some(0) || bytes.contains(&0) {
        return Err(());
    }
    String::from_utf8(bytes).map_err(|_| ())
}
