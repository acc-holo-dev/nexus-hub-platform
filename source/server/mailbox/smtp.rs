use std::{env, net::IpAddr, time::Duration};

use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{Mailbox, header::ContentType},
    transport::smtp::authentication::Credentials,
};
use tokio::time;

const SEND_TIMEOUT: Duration = Duration::from_secs(8);

pub enum SendError {
    Permanent,
    Retry,
}

pub struct Sender {
    from: Mailbox,
    pub test_only: bool,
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
        Ok(Some(Self {
            from,
            transport,
            test_only: mode.as_deref() == Some("test"),
        }))
    }

    pub async fn send(
        &self,
        recipient: &str,
        subject: &str,
        body: String,
        message_id: String,
    ) -> Result<(), SendError> {
        let address = recipient
            .parse::<lettre::Address>()
            .map_err(|_| SendError::Permanent)?;
        let message = Message::builder()
            .from(self.from.clone())
            .to(Mailbox::new(None, address))
            .message_id(Some(message_id))
            .subject(subject)
            .header(ContentType::TEXT_PLAIN)
            .body(body)
            .map_err(|_| SendError::Permanent)?;
        match time::timeout(SEND_TIMEOUT, self.transport.send(message)).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(error)) if error.is_permanent() => Err(SendError::Permanent),
            _ => Err(SendError::Retry),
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
