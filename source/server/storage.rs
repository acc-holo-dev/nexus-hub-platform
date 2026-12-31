use std::{
    collections::BTreeMap,
    fs,
    future::Future,
    io::{self, Read, Write},
    path::PathBuf,
    sync::Arc,
};

use nexus_market::resources::Archive;
use sha2::{Digest, Sha256};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

#[cfg(windows)]
mod windows;

#[cfg(windows)]
use windows::read as open_archive;
#[cfg(not(windows))]
fn open_archive(path: &std::path::Path) -> io::Result<fs::File> {
    fs::File::open(path)
}

pub const MAX_ARCHIVE: usize = 16 * 1024 * 1024;
const MAX_TRANSFERS: u32 = 4;

#[derive(Clone)]
pub struct Storage {
    directory: Arc<PathBuf>,
    transfers: Arc<Semaphore>,
}

pub struct Audit {
    pub missing: Vec<Uuid>,
    pub orphan: Vec<Uuid>,
    pub size_mismatch: Vec<Uuid>,
    pub hash_mismatch: Vec<Uuid>,
    pub unexpected: usize,
}

fn cleanup_failed_write(path: &std::path::Path) {
    if let Err(error) = fs::remove_file(path) {
        eprintln!("Не удалось удалить неполный ZIP ({error}). Выполните storage audit.");
    }
}

impl Storage {
    pub fn open(path: PathBuf) -> io::Result<Self> {
        Self::open_inner(path, true)
    }

    pub fn open_existing(path: PathBuf) -> io::Result<Self> {
        Self::open_inner(path, false)
    }

    /// Сначала создаётся ещё одно имя файла; при неудаче исходное имя сохраняется.
    pub fn isolate_unregistered(&self, id: Uuid, staging: &Storage) -> io::Result<()> {
        #[cfg(windows)]
        {
            windows::directory(&self.directory)?;
            windows::directory(&staging.directory)?;
        }
        let source_root = fs::canonicalize(self.directory.as_ref())?;
        let staging_root = fs::canonicalize(staging.directory.as_ref())?;
        if staging_root.starts_with(&source_root) || source_root.starts_with(&staging_root) {
            return Err(io::Error::other(
                "Нужен отдельный каталог для сохранённых объектов.",
            ));
        }
        let source = source_root.join(format!("{id}.zip"));
        let target = staging_root.join(format!("{id}.zip"));
        if !fs::symlink_metadata(&source)?.file_type().is_file() {
            return Err(io::Error::other("Объект должен быть обычным файлом."));
        }
        #[cfg(windows)]
        drop(open_archive(&source)?);
        // Жёсткая ссылка не перезаписывает существующее имя и не требует копирования.
        fs::hard_link(&source, &target)?;
        // На Unix фиксируем новое имя до удаления старого; при ошибке остаются оба.
        #[cfg(unix)]
        fs::File::open(&staging_root)?.sync_all()?;
        fs::remove_file(&source).map_err(|_| {
            io::Error::other("Объект сохранён в обоих каталогах; проверьте его вручную.")
        })?;
        #[cfg(unix)]
        fs::File::open(&source_root)?.sync_all()?;
        Ok(())
    }

    fn open_inner(path: PathBuf, create: bool) -> io::Result<Self> {
        #[cfg(windows)]
        {
            if create {
                windows::create(&path)?;
            }
            windows::directory(&path)?;
        }
        #[cfg(not(windows))]
        if create {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(&path)?;
        }
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.file_type().is_dir() {
            return Err(io::Error::other(
                "Хранилище ресурсов должно быть обычным каталогом.",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(io::Error::other(
                    "Для каталога ресурсов нужны приватные права (chmod 700).",
                ));
            }
        }
        Ok(Self {
            directory: Arc::new(path),
            transfers: Arc::new(Semaphore::new(MAX_TRANSFERS as usize)),
        })
    }

    /// Сверка не меняет файлы и не следует по ссылкам.
    pub async fn audit(&self, references: Vec<Archive>) -> io::Result<Audit> {
        let directory = self.directory.clone();
        tokio::task::spawn_blocking(move || {
            let mut remaining: BTreeMap<Uuid, Archive> = references
                .into_iter()
                .map(|archive| (archive.id, archive))
                .collect();
            let mut report = Audit {
                missing: Vec::new(),
                orphan: Vec::new(),
                size_mismatch: Vec::new(),
                hash_mismatch: Vec::new(),
                unexpected: 0,
            };
            #[cfg(windows)]
            windows::directory(&directory)?;
            for entry in fs::read_dir(directory.as_ref())? {
                let entry = entry?;
                let name = entry.file_name();
                let Some(name) = name.to_str() else {
                    report.unexpected += 1;
                    continue;
                };
                let id = name.strip_suffix(".zip").and_then(|value| {
                    if value.len() != 36
                        || !value
                            .bytes()
                            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f' | b'-'))
                    {
                        return None;
                    }
                    Uuid::parse_str(value).ok()
                });
                let Some(id) = id else {
                    report.unexpected += 1;
                    continue;
                };
                let metadata = fs::symlink_metadata(entry.path())?;
                if !metadata.file_type().is_file() {
                    report.unexpected += 1;
                    continue;
                }
                #[cfg(windows)]
                let file = open_archive(&entry.path())?;
                match remaining.remove(&id) {
                    Some(expected)
                        if u64::try_from(expected.size_bytes).ok() != Some(metadata.len()) =>
                    {
                        report.size_mismatch.push(id);
                    }
                    Some(expected) => {
                        if metadata.len() == 0 || metadata.len() > MAX_ARCHIVE as u64 {
                            return Err(io::Error::other("Недопустимый размер объекта в реестре."));
                        }
                        #[cfg(not(windows))]
                        let file = open_archive(&entry.path())?;
                        if !file.metadata()?.file_type().is_file() {
                            return Err(io::Error::other("Объект изменился во время сверки."));
                        }
                        let mut reader = file.take((MAX_ARCHIVE + 1) as u64);
                        let mut hash = Sha256::new();
                        let mut buffer = [0u8; 65536];
                        let mut size = 0u64;
                        loop {
                            let count = reader.read(&mut buffer)?;
                            if count == 0 {
                                break;
                            }
                            size += count as u64;
                            hash.update(&buffer[..count]);
                        }
                        if size != metadata.len() {
                            return Err(io::Error::other(
                                "Размер объекта изменился во время сверки.",
                            ));
                        }
                        if hash.finalize()[..] != expected.sha256[..] {
                            report.hash_mismatch.push(id);
                        }
                    }
                    None => report.orphan.push(id),
                }
            }
            report.missing.extend(remaining.into_keys());
            report.orphan.sort_unstable();
            report.size_mismatch.sort_unstable();
            report.hash_mismatch.sort_unstable();
            Ok(report)
        })
        .await
        .map_err(io::Error::other)?
    }

    pub fn try_transfer(&self) -> Option<OwnedSemaphorePermit> {
        self.transfers.clone().try_acquire_owned().ok()
    }

    /// Продолжает фиксацию после отключения HTTP-клиента, удерживая слот передачи.
    pub fn spawn_protected<F>(
        &self,
        permit: OwnedSemaphorePermit,
        future: F,
    ) -> tokio::task::JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        tokio::spawn(async move {
            let _permit = permit;
            future.await
        })
    }

    /// Вызывать только после остановки приёма новых запросов.
    pub async fn drain_transfers(&self) -> Result<(), tokio::sync::AcquireError> {
        let _permits = self.transfers.acquire_many(MAX_TRANSFERS).await?;
        Ok(())
    }

    /// Учитываем все файлы, включая оставшиеся после неопределённого COMMIT.
    pub async fn check_capacity(
        &self,
        incoming: usize,
        max_bytes: i64,
        max_files: i64,
    ) -> io::Result<bool> {
        let directory = self.directory.clone();
        tokio::task::spawn_blocking(move || {
            let max_bytes = u64::try_from(max_bytes).map_err(io::Error::other)?;
            let max_files = u64::try_from(max_files).map_err(io::Error::other)?;
            let Some(budget) = max_bytes.checked_sub(incoming as u64) else {
                return Ok(false);
            };
            let mut used = 0u64;
            let mut count = 0u64;
            #[cfg(windows)]
            windows::directory(&directory)?;
            for entry in fs::read_dir(directory.as_ref())? {
                // DirEntry не следует по символьным ссылкам и использует данные перечисления на Windows.
                let metadata = entry?.metadata()?;
                if !metadata.file_type().is_file() {
                    return Err(io::Error::other(
                        "В хранилище обнаружен неожиданный объект.",
                    ));
                }
                used = used
                    .checked_add(metadata.len())
                    .ok_or_else(|| io::Error::other("Переполнение размера хранилища."))?;
                count = count
                    .checked_add(1)
                    .ok_or_else(|| io::Error::other("Переполнение числа файлов."))?;
                if used > budget || count >= max_files {
                    return Ok(false);
                }
            }
            Ok(count < max_files)
        })
        .await
        .map_err(io::Error::other)?
    }

    pub async fn save(&self, bytes: Vec<u8>) -> io::Result<Archive> {
        if bytes.is_empty() || bytes.len() > MAX_ARCHIVE {
            return Err(io::Error::other("Недопустимый размер файла."));
        }
        let id = Uuid::now_v7();
        let path = self.path(id);
        tokio::task::spawn_blocking(move || {
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            #[cfg(windows)]
            windows::directory(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
            let mut file = options.open(&path)?;
            #[cfg(windows)]
            if let Err(error) = windows::verify(&file, false) {
                drop(file);
                cleanup_failed_write(&path);
                return Err(error);
            }
            let result = (|| -> io::Result<()> {
                #[cfg(test)]
                if std::env::var_os("NEXUS_TEST_PARTIAL_WRITE").is_some() {
                    file.write_all(&bytes[..bytes.len() / 2])?;
                    std::process::exit(86);
                }
                file.write_all(&bytes)?;
                file.sync_all()?;
                #[cfg(unix)]
                fs::File::open(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?.sync_all()?;
                Ok(())
            })();
            drop(file);
            if let Err(error) = result {
                if error.kind() == io::ErrorKind::StorageFull {
                    eprintln!("Хранилище ZIP заполнено. Освободите место и повторите загрузку.");
                }
                cleanup_failed_write(&path);
                return Err(error);
            }
            Ok(Archive {
                id,
                size_bytes: bytes.len() as i64,
                sha256: Sha256::digest(&bytes).to_vec(),
            })
        })
        .await
        .map_err(io::Error::other)?
    }

    pub async fn remove_unregistered(&self, id: Uuid) {
        let path = self.path(id);
        if tokio::task::spawn_blocking(move || cleanup_failed_write(&path))
            .await
            .is_err()
        {
            eprintln!("Не удалось завершить очистку ZIP {id}. Выполните storage audit.");
        }
    }

    pub async fn read(&self, reference: &Archive) -> io::Result<Vec<u8>> {
        let path = self.path(reference.id);
        let size = usize::try_from(reference.size_bytes)
            .ok()
            .filter(|size| (1..=MAX_ARCHIVE).contains(size))
            .ok_or_else(|| io::Error::other("Размер объекта выходит за пределы хранилища."))?;
        let expected = reference.sha256.clone();
        tokio::task::spawn_blocking(move || {
            if !fs::symlink_metadata(&path)?.file_type().is_file() {
                return Err(io::Error::other("Файл ресурса отсутствует."));
            }
            let mut bytes = Vec::with_capacity(size);
            #[cfg(windows)]
            windows::directory(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
            open_archive(&path)?
                .take((size + 1) as u64)
                .read_to_end(&mut bytes)?;
            if bytes.len() != size || Sha256::digest(&bytes)[..] != expected {
                return Err(io::Error::other("Целостность файла не подтверждена."));
            }
            Ok(bytes)
        })
        .await
        .map_err(io::Error::other)?
    }

    fn path(&self, id: Uuid) -> PathBuf {
        self.directory.join(format!("{id}.zip"))
    }
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, time::Duration};

    use sqlx::postgres::PgPoolOptions;
    use tokio::sync::oneshot;

    use super::Storage;

    #[tokio::test]
    #[ignore]
    async fn interrupted_zip_fixture() {
        let path = PathBuf::from(std::env::var_os("NEXUS_TEST_PARTIAL_WRITE").unwrap());
        let storage = Storage::open(path.clone()).unwrap();
        let data = std::fs::read(path.parent().unwrap().join("fixture.zip")).unwrap();
        storage.save(data).await.unwrap();
        panic!("Ожидалось прерывание записи");
    }

    #[tokio::test]
    async fn protected_upload_keeps_lock_after_caller_cancellation() {
        let (Ok(url), Ok(directory)) = (
            std::env::var("NEXUS_TEST_DATABASE_URL"),
            std::env::var("NEXUS_TEST_STORAGE_DIR"),
        ) else {
            eprintln!("Нет параметров тестовой PostgreSQL и хранилища.");
            return;
        };
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .connect(&url)
            .await
            .unwrap();
        let storage = Storage::open(PathBuf::from(directory).join("protected-test")).unwrap();
        let permit = storage.try_transfer().unwrap();
        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let (written_tx, written_rx) = oneshot::channel();
        let protected = storage.spawn_protected(permit, {
            let pool = pool.clone();
            let storage = storage.clone();
            async move {
                let mut transaction = pool.begin().await.unwrap();
                sqlx::query(
                    "SELECT singleton FROM ops.storage_limits WHERE singleton = true FOR UPDATE",
                )
                .execute(&mut *transaction)
                .await
                .unwrap();
                assert!(started_tx.send(()).is_ok());
                release_rx.await.unwrap();
                let archive = storage.save(b"completed archive".to_vec()).await.unwrap();
                transaction.commit().await.unwrap();
                assert!(written_tx.send(archive).is_ok());
            }
        });
        let caller = tokio::spawn(async move { protected.await.unwrap() });
        started_rx.await.unwrap();
        caller.abort();
        assert!(caller.await.unwrap_err().is_cancelled());

        let mut competing = tokio::spawn({
            let pool = pool.clone();
            async move {
                let mut transaction = pool.begin().await.unwrap();
                sqlx::query(
                    "SELECT singleton FROM ops.storage_limits WHERE singleton = true FOR UPDATE",
                )
                .execute(&mut *transaction)
                .await
                .unwrap();
                transaction.rollback().await.unwrap();
            }
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(250), &mut competing)
                .await
                .is_err()
        );
        let mut drain = tokio::spawn({
            let storage = storage.clone();
            async move { storage.drain_transfers().await.unwrap() }
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(250), &mut drain)
                .await
                .is_err()
        );
        assert!(release_tx.send(()).is_ok());
        let archive = tokio::time::timeout(Duration::from_secs(10), written_rx)
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), &mut competing)
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), &mut drain)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            std::fs::read(storage.path(archive.id)).unwrap(),
            b"completed archive"
        );
        pool.close().await;
    }
}
