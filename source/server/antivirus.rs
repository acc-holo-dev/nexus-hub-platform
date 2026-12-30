use std::{net::SocketAddr, sync::OnceLock, time::Duration};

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
    scan(b"NEXUS startup check").await
}

pub fn status() -> &'static str {
    if ADDRESS.get().is_some() {
        "clamav-no-detection"
    } else {
        "not-scanned"
    }
}

pub async fn scan(bytes: &[u8]) -> Result<(), ()> {
    let Some(&addr) = ADDRESS.get() else {
        return Ok(());
    };
    timeout(LIMIT, async {
        let before = version(addr).await?;
        let mut socket = TcpStream::connect(addr).await.map_err(|_| ())?;
        socket.write_all(b"zINSTREAM\0").await.map_err(|_| ())?;
        for chunk in bytes.chunks(65536) {
            socket.write_u32(chunk.len() as u32).await.map_err(|_| ())?;
            socket.write_all(chunk).await.map_err(|_| ())?;
        }
        socket.write_u32(0).await.map_err(|_| ())?;
        if reply(socket).await? != "stream: OK" || before != version(addr).await? {
            return Err(());
        }
        Ok(())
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
