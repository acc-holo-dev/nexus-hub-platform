use std::{env, net::IpAddr, time::Duration};

use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{Mailbox, header::ContentType},
    transport::smtp::authentication::Credentials,
};
use nexus_people::notifications::email::{self, Job, Outcome};
use sqlx::PgPool;
use tokio::{sync::watch, time};

const SEND_TIMEOUT: Duration = Duration::from_secs(8);

pub struct Sender {
    from: Mailbox,
    transport: AsyncSmtpTransport<Tokio1Executor>,
}

impl Sender {
    pub fn from_env() -> Result<Option<Self>, &'static str> {
        let mode = setting("NEXUS_NOTIFICATION_SMTP")?;
        if mode.as_deref().is_none_or(|value| value == "off") {
            return Ok(None);
        }
        let host = setting("NEXUS_SMTP_HOST")?.ok_or("Задайте NEXUS_SMTP_HOST.")?;
        let from = setting("NEXUS_SMTP_FROM")?
            .and_then(|value| value.parse::<Mailbox>().ok())
            .ok_or("Задайте корректный NEXUS_SMTP_FROM.")?;
        let port = setting("NEXUS_SMTP_PORT")?
            .map(|value| value.parse::<u16>().ok().filter(|port| *port > 0))
            .unwrap_or(Some(587))
            .ok_or("Укажите допустимый NEXUS_SMTP_PORT.")?;
        let username = setting("NEXUS_SMTP_USERNAME")?;
        let password = setting("NEXUS_SMTP_PASSWORD")?;
        let mut builder = match mode.as_deref() {
            Some("starttls") => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&host)
                .map_err(|_| "Проверьте имя SMTP-сервера и конфигурацию STARTTLS.")?,
            Some("test")
                if setting("NEXUS_ENV")?.as_deref() == Some("test")
                    && host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
                    && username.is_none()
                    && password.is_none() =>
            {
                AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host)
            }
            _ => return Err("Для SMTP выберите starttls или тестовый режим на loopback."),
        };
        match (username, password) {
            (Some(username), Some(password)) if !username.is_empty() && !password.is_empty() => {
                builder = builder.credentials(Credentials::new(username, password));
            }
            (None, None) => {}
            _ => return Err("Укажите SMTP-логин и пароль вместе."),
        }
        let transport = builder.port(port).timeout(Some(SEND_TIMEOUT)).build();
        Ok(Some(Self { from, transport }))
    }

    async fn send(&self, job: &Job, recipient: &str) -> Outcome {
        let Ok(to) = recipient.parse::<lettre::Address>() else {
            return Outcome::Failed;
        };
        let subject = if job.reply {
            "Поддержка NEXUS HUB ответила"
        } else {
            "Обращение в NEXUS HUB закрыто"
        };
        let message = Message::builder()
            .from(self.from.clone())
            .to(Mailbox::new(None, to))
            .message_id(Some(format!("<{}@nexus-hub.invalid>", job.id)))
            .subject(subject)
            .header(ContentType::TEXT_PLAIN)
            .body(
                "Откройте раздел «Поддержка» в кабинете NEXUS HUB, чтобы посмотреть обращение."
                    .to_owned(),
            );
        let Ok(message) = message else {
            return Outcome::Failed;
        };
        match time::timeout(SEND_TIMEOUT, self.transport.send(message)).await {
            Ok(Ok(_)) => Outcome::Accepted,
            Ok(Err(error)) if error.is_permanent() => Outcome::Failed,
            _ => Outcome::Retry,
        }
    }
}

fn setting(name: &str) -> Result<Option<String>, &'static str> {
    match env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(_) => Err("Некорректная кодировка настроек SMTP."),
    }
}

pub async fn work(pool: PgPool, sender: Sender, mut stop: watch::Receiver<bool>) {
    loop {
        tokio::select! {
            _ = stop.changed() => break,
            _ = time::sleep(Duration::from_secs(1)) => {}
        }
        if deliver_one(&pool, &sender).await.is_err() {
            eprintln!("P25: очередь электронной почты временно недоступна.");
        }
    }
}

async fn deliver_one(pool: &PgPool, sender: &Sender) -> Result<(), sqlx::Error> {
    let Some(job) = email::claim(pool).await? else {
        return Ok(());
    };
    let mut tx = pool.begin().await?;
    if !email::lock_job(&mut tx, &job).await? {
        return Ok(());
    }
    let outcome = match email::recipient(&mut tx, &job).await? {
        Some(recipient) => sender.send(&job, &recipient).await,
        None => Outcome::Cancelled,
    };
    email::finish(&mut tx, &job, outcome).await?;
    tx.commit().await
}
