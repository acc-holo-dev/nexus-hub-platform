use std::{
    io::{self, Read, Write},
    path::Path,
    process::Stdio,
    time::Duration,
};

use nexus_market::resources::{Error, Resources, ScanClaim};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::watch,
};
mod validate;

use crate::storage::{MAX_ARCHIVE, Storage};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

const MEMORY: usize = 256 * 1024 * 1024;
const CPU_SECONDS: u64 = 10;
const WORKER_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_WORKER_REPLY: u64 = 1024;

pub async fn work(resources: Resources, storage: Storage, mut stop: watch::Receiver<bool>) {
    let mut delay = Duration::ZERO;
    let mut batch = 0;
    while !*stop.borrow() {
        tokio::select! {
            _ = stop.changed() => return,
            _ = tokio::time::sleep(delay) => {}
        }
        // По одному дочернему процессу. Пауза между сериями оставляет время интерактивным операциям.
        delay = match scan_one(&resources, &storage).await {
            Ok(true) if batch < 7 => {
                batch += 1;
                delay = Duration::ZERO;
                continue;
            }
            Ok(true) => Duration::from_millis(100),
            Ok(false) => Duration::from_millis(500),
            Err(_) => {
                eprintln!("Не удалось обновить очередь проверки ZIP. Проверка повторится.");
                Duration::from_secs(3)
            }
        };
        batch = 0;
    }
}

async fn scan_one(resources: &Resources, storage: &Storage) -> Result<bool, Error> {
    scan_one_using(resources, storage, None).await
}

async fn scan_one_using(
    resources: &Resources,
    storage: &Storage,
    executable: Option<&Path>,
) -> Result<bool, Error> {
    let Some(claim) = resources.claim_scan().await? else {
        return Ok(false);
    };
    match scan_archive(resources, storage, &claim, executable).await {
        Ok(verdict) => {
            claim
                .finish(verdict.as_ref().map(|_| ()).map_err(String::as_str))
                .await
        }
        Err(()) => {
            eprintln!("Не удалось проверить файл из карантина. Проверка будет повторена.");
            claim.retry().await
        }
    }?;
    Ok(true)
}

async fn scan_archive(
    resources: &Resources,
    storage: &Storage,
    claim: &ScanClaim,
    override_executable: Option<&Path>,
) -> Result<Result<(), String>, ()> {
    let bytes = storage.read(&claim.archive).await.map_err(|_| ())?;
    #[cfg(not(test))]
    let executable = std::env::current_exe().map_err(|_| ())?;
    // В тесте путь задаётся только для одноразового тестового процесса.
    #[cfg(test)]
    let executable = std::env::var_os("NEXUS_TEST_WORKER_PATH")
        .map(std::path::PathBuf::from)
        .ok_or(())?;
    let mut command = Command::new(override_executable.unwrap_or(&executable));
    command.arg("__scan-worker");
    let verdict = run_worker(command, &bytes, WORKER_TIMEOUT).await?;
    if verdict.is_ok() {
        crate::antivirus::scan(resources, &claim.archive, &bytes, "upload").await?;
    }
    Ok(verdict)
}

/// Время запуска защиты и передачи по каналам входит в общий бюджет.
async fn run_worker(
    mut command: Command,
    bytes: &[u8],
    deadline: Duration,
) -> Result<Result<(), String>, ()> {
    command
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        // Посреднику нужны системные пути для создания профиля AppContainer.
        for key in ["SystemRoot", "USERPROFILE", "LOCALAPPDATA", "APPDATA"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        command.current_dir(std::env::temp_dir());
    }
    let mut child = command.spawn().map_err(|_| ())?;
    let mut input = child.stdin.take().ok_or(())?;
    let output = child.stdout.take().ok_or(())?;
    tokio::time::timeout(deadline, async move {
        input.write_all(bytes).await.map_err(|_| ())?;
        drop(input);
        let mut reply = Vec::new();
        output
            .take(MAX_WORKER_REPLY + 1)
            .read_to_end(&mut reply)
            .await
            .map_err(|_| ())?;
        let status = child.wait().await.map_err(|_| ())?;
        if reply.len() as u64 > MAX_WORKER_REPLY {
            return Err(());
        }
        match status.code() {
            Some(0) if reply == b"OK" => Ok(Ok(())),
            Some(2) => {
                let reason = String::from_utf8(reply).map_err(|_| ())?;
                if reason.is_empty() || reason.chars().any(char::is_control) {
                    return Err(());
                }
                Ok(Err(reason))
            }
            _ => Err(()),
        }
    })
    .await
    .map_err(|_| ())?
}

/// Выполняется до создания среды Tokio и подключения к PostgreSQL.
pub fn dispatch(mode: &str) -> Option<io::Result<()>> {
    match mode {
        "__scan-worker" => Some(isolate(false)),
        #[cfg(debug_assertions)]
        "__scan-probe" => Some(isolate(true)),
        #[cfg(windows)]
        "__scan-contained" => Some(windows::verify().and_then(|_| worker(false))),
        #[cfg(all(windows, debug_assertions))]
        "__scan-contained-probe" => Some(windows::verify().and_then(|_| worker(true))),
        _ => None,
    }
}

fn isolate(probe: bool) -> io::Result<()> {
    #[cfg(windows)]
    return windows::launch(probe);
    #[cfg(target_os = "linux")]
    return linux::enter().and_then(|_| worker(probe));
    #[cfg(not(any(windows, target_os = "linux")))]
    Err(io::ErrorKind::Unsupported.into())
}

fn worker(probe: bool) -> io::Result<()> {
    if probe {
        #[cfg(debug_assertions)]
        return probe_limits();
        #[cfg(not(debug_assertions))]
        return Err(io::ErrorKind::Unsupported.into());
    }
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take((MAX_ARCHIVE + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() > MAX_ARCHIVE {
        return Err(io::Error::other("Недопустимый размер архива."));
    }
    match validate::validate(&bytes) {
        Ok(()) => io::stdout().write_all(b"OK"),
        Err(reason) => {
            io::stdout().write_all(reason.as_bytes())?;
            io::stdout().flush()?;
            std::process::exit(2);
        }
    }
}

/// Только для нативного сценария debug. Не обрабатывает архивы и не снимает защиту.
#[cfg(debug_assertions)]
fn probe_limits() -> io::Result<()> {
    use std::io::BufRead;

    let mut lines = io::stdin().lock().lines();
    let path = lines.next().ok_or(io::ErrorKind::UnexpectedEof)??;
    let port: u16 = lines
        .next()
        .ok_or(io::ErrorKind::UnexpectedEof)??
        .parse()
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    if std::fs::File::open(path).err().map(|e| e.kind()) != Some(io::ErrorKind::PermissionDenied) {
        return Err(io::Error::other("private file check"));
    }
    // Windows может молча отбрасывать соединение. Тайм-аут TCP не должен
    // расходовать весь бюджет до проверки лимита CPU.
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    if std::net::TcpStream::connect_timeout(&address, Duration::from_secs(2)).is_ok() {
        return Err(io::Error::other("network check"));
    }
    if Vec::<u8>::new().try_reserve_exact(MEMORY + 1).is_ok() {
        return Err(io::Error::other("memory check"));
    }
    io::stdout().write_all(b"protected")?;
    io::stdout().flush()?;
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(22) {
        std::hint::spin_loop();
    }
    // До этой точки процесс с действующим лимитом CPU не должен дойти.
    io::stdout().write_all(b"overrun")
}

#[cfg(test)]
mod tests {
    use std::{io::Write, path::PathBuf, time::Duration};

    use nexus_market::resources::Resources;
    use nexus_people::identity::{Identity, Login, Token};
    use sqlx::postgres::PgPoolOptions;
    use zip::write::SimpleFileOptions;

    use super::{Storage, run_worker, scan_one, scan_one_using};

    #[test]
    #[ignore]
    fn hung_worker_fixture() {
        std::thread::sleep(Duration::from_secs(10));
    }

    #[tokio::test]
    async fn worker_timeout_and_unexpected_exit_are_fail_closed() {
        let exe = std::env::current_exe().unwrap();
        let mut hanging = tokio::process::Command::new(&exe);
        hanging.args([
            "--ignored",
            "--exact",
            "jobs::scan::tests::hung_worker_fixture",
            "--nocapture",
        ]);
        let start = std::time::Instant::now();
        assert!(
            run_worker(hanging, b"zip", Duration::from_millis(300))
                .await
                .is_err()
        );
        assert!(start.elapsed() >= Duration::from_millis(250));
        assert!(start.elapsed() < Duration::from_secs(5));

        let mut malformed = tokio::process::Command::new(exe);
        malformed.arg("--not-a-real-test-option");
        assert!(
            run_worker(malformed, b"zip", Duration::from_secs(5))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn storage_retry_survives_missing_file_and_does_not_block_queue() {
        let (Ok(url), Ok(directory)) = (
            std::env::var("NEXUS_TEST_DATABASE_URL"),
            std::env::var("NEXUS_TEST_STORAGE_DIR"),
        ) else {
            eprintln!("Нет параметров тестовой PostgreSQL и хранилища.");
            return;
        };
        let pool = PgPoolOptions::new()
            .max_connections(8)
            .connect(&url)
            .await
            .unwrap();
        let identity = Identity::new(pool.clone()).unwrap();
        let pending = identity
            .register(
                "scantest",
                "scan@example.test",
                "длинный пароль для теста".to_owned(),
            )
            .await
            .unwrap();
        let token = pending.token.encoded();
        pending.commit().await.unwrap();
        identity
            .confirm_email(&Token::parse(&token).unwrap())
            .await
            .unwrap();
        let Login::Session(token) = identity
            .login("scantest", "длинный пароль для теста".to_owned())
            .await
            .unwrap()
        else {
            panic!("Ожидается сеанс")
        };
        let principal = identity.principal(&token).await.unwrap().unwrap();
        let market = Resources::new(pool.clone());
        let storage = Storage::open(PathBuf::from(&directory)).unwrap();
        assert!(storage.check_capacity(1, 10, 2).await.unwrap());
        std::fs::write(PathBuf::from(&directory).join("неучтённый-файл"), b"12345").unwrap();
        assert!(!storage.check_capacity(6, 10, 2).await.unwrap());
        assert!(!storage.check_capacity(1, 10, 1).await.unwrap());
        std::fs::remove_file(PathBuf::from(&directory).join("неучтённый-файл")).unwrap();

        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        writer
            .start_file("meta.xml", SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"<meta />").unwrap();
        let data = writer.finish().unwrap().into_inner();
        let first = storage.save(data.clone()).await.unwrap();
        let second = storage.save(data).await.unwrap();
        let file = PathBuf::from(&directory).join(format!("{}.zip", first.id));
        let backup = PathBuf::from(&directory).join("test-temporary-backup");
        std::fs::rename(&file, &backup).unwrap();

        let mut transaction = pool.begin().await.unwrap();
        principal.lock(&mut transaction).await.unwrap();
        let first_product = market
            .create(&mut transaction, principal.account_id(), "Первый", "")
            .await
            .unwrap();
        let second_product = market
            .create(&mut transaction, principal.account_id(), "Второй", "")
            .await
            .unwrap();
        market
            .enqueue(
                &mut transaction,
                principal.account_id(),
                first_product,
                &first,
            )
            .await
            .unwrap();
        market
            .enqueue(
                &mut transaction,
                principal.account_id(),
                second_product,
                &second,
            )
            .await
            .unwrap();
        transaction.commit().await.unwrap();

        scan_one(&market, &storage).await.unwrap();
        let (state, failures): (String, i32) =
            sqlx::query_as("SELECT state, scan_failures FROM market.versions WHERE id = $1")
                .bind(first.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!((state.as_str(), failures), ("quarantine", 1));
        scan_one(&market, &storage).await.unwrap();
        let state: String = sqlx::query_scalar("SELECT state FROM market.versions WHERE id = $1")
            .bind(second.id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(state, "pending_review");

        std::fs::rename(&backup, &file).unwrap();
        sqlx::query("UPDATE market.versions SET scan_retry_at = now() WHERE id = $1")
            .bind(first.id)
            .execute(&pool)
            .await
            .unwrap();
        // Недоступный бинарник не может превратить архив в проверенный.
        scan_one_using(
            &market,
            &storage,
            Some(&PathBuf::from(&directory).join("missing-worker")),
        )
        .await
        .unwrap();
        let (state, failures): (String, i32) =
            sqlx::query_as("SELECT state, scan_failures FROM market.versions WHERE id = $1")
                .bind(first.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!((state.as_str(), failures), ("quarantine", 2));
        sqlx::query("UPDATE market.versions SET scan_retry_at = now() WHERE id = $1")
            .bind(first.id)
            .execute(&pool)
            .await
            .unwrap();
        scan_one(&market, &storage).await.unwrap();
        let state: String = sqlx::query_scalar("SELECT state FROM market.versions WHERE id = $1")
            .bind(first.id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(state, "pending_review");
        pool.close().await;
    }
}
