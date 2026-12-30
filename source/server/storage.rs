use std::{
    fs,
    io::{self, Read, Write},
    path::PathBuf,
    sync::Arc,
};

use nexus_market::resources::Archive;
use sha2::{Digest, Sha256};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

pub const MAX_ARCHIVE: usize = 16 * 1024 * 1024;

#[derive(Clone)]
pub struct Storage {
    directory: Arc<PathBuf>,
    transfers: Arc<Semaphore>,
}

impl Storage {
    pub fn open(path: PathBuf) -> io::Result<Self> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path)?;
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
            transfers: Arc::new(Semaphore::new(4)),
        })
    }

    pub fn try_transfer(&self) -> Option<OwnedSemaphorePermit> {
        self.transfers.clone().try_acquire_owned().ok()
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
            let mut used = 0u64;
            let mut count = 0u64;
            for entry in fs::read_dir(directory.as_ref())? {
                let metadata = fs::symlink_metadata(entry?.path())?;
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
                if used > max_bytes || count >= max_files {
                    return Ok(false);
                }
            }
            Ok(used
                .checked_add(incoming as u64)
                .is_some_and(|size| size <= max_bytes)
                && count < max_files)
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
            let mut file = options.open(&path)?;
            let result = file.write_all(&bytes).and_then(|_| file.sync_all());
            drop(file);
            if let Err(error) = result {
                let _ = fs::remove_file(&path);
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
        let _ = tokio::task::spawn_blocking(move || fs::remove_file(path)).await;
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
            fs::File::open(path)?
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
