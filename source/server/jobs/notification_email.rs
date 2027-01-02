use std::{sync::Arc, time::Duration};

use nexus_people::notifications::email::{self, Outcome};
use sqlx::PgPool;
use tokio::{sync::watch, time};

use crate::mailbox::smtp::{SendError, Sender};

pub async fn work(pool: PgPool, sender: Arc<Sender>, mut stop: watch::Receiver<bool>) {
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
        Some(recipient) => {
            let subject = if job.reply {
                "Поддержка NEXUS HUB ответила"
            } else {
                "Обращение в NEXUS HUB закрыто"
            };
            let body =
                "Откройте раздел «Поддержка» в кабинете NEXUS HUB, чтобы посмотреть обращение."
                    .to_owned();
            let id = format!("<{}@nexus-hub.invalid>", job.id);
            match sender.send(&recipient, subject, body, id).await {
                Ok(()) => Outcome::Accepted,
                Err(SendError::Permanent) => Outcome::Failed,
                Err(SendError::Retry) => Outcome::Retry,
            }
        }
        None => Outcome::Cancelled,
    };
    email::finish(&mut tx, &job, outcome).await?;
    tx.commit().await
}
