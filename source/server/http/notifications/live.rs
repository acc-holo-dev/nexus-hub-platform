use std::{convert::Infallible, time::Duration};

use axum::{
    extract::State,
    http::{HeaderMap, HeaderValue},
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
};
use futures_util::{StreamExt, stream};
use nexus_people::{
    identity::{Principal, Token},
    notifications,
};
use sqlx::PgPool;
use tokio::sync::{Notify, Semaphore, SemaphorePermit};
use uuid::Uuid;

use crate::{
    app::App,
    http::{SESSION_COOKIE, cookie},
    view::AppError,
};

static WAKE: Notify = Notify::const_new();
static STREAMS: Semaphore = Semaphore::const_new(64);

pub(crate) fn wake() {
    // Только после COMMIT. Потребитель перечитывает свою область, содержимое не передаётся.
    WAKE.notify_waiters();
}

pub(crate) fn passive_request(headers: &HeaderMap) -> bool {
    headers
        .get("x-nexus-live")
        .is_some_and(|value| value == "1")
}

pub(crate) async fn account(
    app: &App,
    headers: &HeaderMap,
) -> Result<(Token, Principal), AppError> {
    let token = cookie(headers, SESSION_COOKIE).ok_or(AppError::SignIn)?;
    let user = app
        .people
        .passive_principal(&token)
        .await?
        .ok_or(AppError::SignIn)?;
    Ok((token, user))
}

pub(crate) enum Subscriber {
    Account(Principal),
    Guest { ticket: Uuid, session: Token },
}

impl Subscriber {
    async fn revision(&self, pool: &PgPool) -> Result<(i64, i64), AppError> {
        let mut tx = pool.begin().await?;
        let revision = match self {
            Self::Account(user) => {
                user.lock(&mut tx).await?;
                notifications::revision_for_account(&mut tx, user.account_id()).await?
            }
            Self::Guest { ticket, session } => {
                notifications::revision_for_guest(&mut tx, *ticket, session).await?
            }
        };
        tx.commit().await?;
        Ok(revision)
    }
}

struct Connection {
    pool: PgPool,
    subscriber: Subscriber,
    version: (i64, i64),
    start: bool,
    ended: bool,
    _permit: SemaphorePermit<'static>,
}

pub async fn account_events(
    State(app): State<App>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let (_, user) = account(&app, &headers).await?;
    respond(app, Subscriber::Account(user)).await
}

pub(crate) async fn respond(app: App, subscriber: Subscriber) -> Result<Response, AppError> {
    let permit = STREAMS.try_acquire().map_err(|_| AppError::Busy)?;
    let version = subscriber.revision(&app.pool).await?;
    let connection = Connection {
        pool: app.pool,
        subscriber,
        version,
        start: true,
        ended: false,
        _permit: permit,
    };
    let mut shutdown = app.stream_shutdown;
    let events = stream::unfold(connection, next_event).take_until(async move {
        let _ = shutdown.wait_for(|requested| *requested).await;
    });
    let mut response = Sse::new(events)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response();
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok(response)
}

async fn next_event(mut connection: Connection) -> Option<(Result<Event, Infallible>, Connection)> {
    if connection.ended {
        return None;
    }
    if connection.start {
        connection.start = false;
        return Some((
            Ok(Event::default()
                .event("ready")
                .retry(Duration::from_secs(3))
                .data("1")),
            connection,
        ));
    }
    loop {
        // Резервный опрос покрывает отзыв сеанса, другой процесс и пропущенные сигналы.
        tokio::select! {
            _ = WAKE.notified() => tokio::time::sleep(Duration::from_millis(150)).await,
            _ = tokio::time::sleep(Duration::from_secs(2)) => {},
        }
        let event = match connection.subscriber.revision(&connection.pool).await {
            Ok(version) if version == connection.version => continue,
            Ok(version) => {
                connection.version = version;
                "changed"
            }
            Err(AppError::SignIn | AppError::NotFound) => {
                connection.ended = true;
                "expired"
            }
            Err(_) => {
                connection.ended = true;
                "paused"
            }
        };
        return Some((Ok(Event::default().event(event).data("1")), connection));
    }
}
