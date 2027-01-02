pub mod smtp;

use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
    sync::Arc,
};

use nexus_people::identity::PendingConfirmation;
use uuid::Uuid;

#[derive(Clone)]
pub enum Mailbox {
    Local(Arc<PathBuf>),
    Smtp(Arc<smtp::Sender>),
}

static CONFIRMATIONS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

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
        Ok(Self::Local(Arc::new(path)))
    }

    pub fn is_local(&self) -> bool {
        matches!(self, Self::Local(_))
    }

    pub async fn deliver(&self, origin: &str, message: &PendingConfirmation) -> io::Result<()> {
        let body = format!(
            "Подтвердите аккаунт за 30 минут.\n{origin}/account/verify?token={}\n",
            message.token.encoded()
        );
        self.deliver_confirmation(
            Some(&message.username),
            &message.recipient,
            "Подтверждение аккаунта NEXUS HUB",
            body,
        )
        .await
    }

    pub async fn deliver_support(
        &self,
        origin: &str,
        message: &nexus_people::support::guest::Mail,
    ) -> io::Result<()> {
        let body = format!(
            "Откройте ссылку поддержки NEXUS HUB в течение {} минут.\n{origin}/support/verify?token={}\n",
            nexus_people::support::guest::PROOF_MINUTES,
            message.proof.encoded()
        );
        self.deliver_confirmation(
            None,
            &message.recipient,
            "Подтверждение доступа к поддержке NEXUS HUB",
            body,
        )
        .await
    }

    async fn deliver_confirmation(
        &self,
        username: Option<&str>,
        recipient: &str,
        subject: &str,
        body: String,
    ) -> io::Result<()> {
        let id = Uuid::now_v7();
        match self {
            Self::Local(dir) => {
                let login = username.map_or_else(String::new, |name| format!("Логин: {name}\n"));
                let content = format!("Кому: {recipient}\n{login}\n{body}");
                let name = username.unwrap_or("support");
                Self::write(dir.join(format!("{name}-{id}.txt")), content).await
            }
            Self::Smtp(sender) => {
                // Ограничиваем число занятых SMTP-подтверждениями транзакций.
                let _permit = CONFIRMATIONS.try_acquire().map_err(io::Error::other)?;
                sender
                    .send(
                        recipient,
                        subject,
                        body,
                        format!("<{id}@nexus-hub.invalid>"),
                    )
                    .await
                    .map_err(|_| io::Error::other("SMTP не принял подтверждение."))
            }
        }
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
