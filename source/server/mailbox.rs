use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
    sync::Arc,
};

use nexus_people::identity::PendingConfirmation;
use uuid::Uuid;

#[derive(Clone)]
pub struct Mailbox(Arc<PathBuf>);

impl Mailbox {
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
                "Путь к почтовому ящику должен быть каталогом.",
            ));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(io::Error::other(
                    "Каталог локального ящика должен быть закрыт для других пользователей (chmod 700).",
                ));
            }
        }
        Ok(Self(Arc::new(path)))
    }

    pub async fn deliver(&self, origin: &str, message: &PendingConfirmation) -> io::Result<()> {
        let path = self
            .0
            .join(format!("{}-{}.txt", message.username, Uuid::now_v7()));
        let body = format!(
            "Кому: {}\nЛогин: {}\n\nПодтвердите аккаунт за 30 минут.\n{origin}/account/verify?token={}\n",
            message.recipient,
            message.username,
            message.token.encoded()
        );
        Self::write(path, body).await
    }

    pub async fn deliver_support(
        &self,
        origin: &str,
        message: &nexus_people::support::guest::Mail,
    ) -> io::Result<()> {
        let path = self.0.join(format!("support-{}.txt", Uuid::now_v7()));
        let body = format!(
            "Кому: {}\n\nОткройте ссылку поддержки NEXUS HUB в течение {} минут.\n{origin}/support/verify?token={}\n",
            message.recipient,
            nexus_people::support::guest::PROOF_MINUTES,
            message.proof.encoded()
        );
        Self::write(path, body).await
    }

    async fn write(path: PathBuf, body: String) -> io::Result<()> {
        tokio::task::spawn_blocking(move || {
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&path)?;
            let result = file
                .write_all(body.as_bytes())
                .and_then(|_| file.sync_all());
            drop(file);
            if result.is_err() {
                let _ = fs::remove_file(&path);
            }
            result
        })
        .await
        .map_err(io::Error::other)?
    }
}
