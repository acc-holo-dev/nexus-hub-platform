pub(crate) mod live;
pub(crate) mod preferences;

use askama::Template;
use axum::{
    Form,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{Redirect, Response},
};
use nexus_foundation::{Page, Pagination};
use nexus_people::notifications::{self, Feed, Notice};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    app::App,
    view::{self, AppError, Shell},
};

const URL: &str = "/cabinet/notifications";

#[derive(Template)]
#[template(path = "pages/workspace/notifications.html")]
struct Inbox {
    shell: Shell,
    page: Page<Notice>,
    unread: i64,
    csrf: String,
    guest_ticket: Option<Uuid>,
    ticket_root: &'static str,
    read_path: String,
    live_path: String,
}

pub async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    Query(page): Query<Pagination>,
) -> Result<Response, AppError> {
    let (token, user) = if live::passive_request(&headers) {
        live::account(&app, &headers).await?
    } else {
        super::authenticate(&app, &headers).await?
    };
    let account = user.account_id();
    let mut tx = app.pool.begin().await?;
    user.lock(&mut tx).await?;
    let feed = notifications::for_account(&mut tx, account, page).await?;
    tx.commit().await?;
    let shell = super::member_shell(&app, &user, "notifications").await?;
    Ok(render(shell, feed, token.csrf(), None))
}

pub(crate) fn render(
    shell: Shell,
    feed: Feed,
    csrf: String,
    guest_ticket: Option<Uuid>,
) -> Response {
    let (ticket_root, read_path) = match guest_ticket {
        Some(id) => (
            "/support/tickets",
            format!("/support/tickets/{id}/notifications/read"),
        ),
        None => ("/cabinet/tickets", format!("{URL}/read")),
    };
    let live_path = match guest_ticket {
        Some(id) => format!("/support/tickets/{id}/notifications/events"),
        None => "/events/notifications".to_owned(),
    };
    view::render(
        StatusCode::OK,
        Inbox {
            shell,
            page: feed.page,
            unread: feed.unread,
            csrf,
            guest_ticket,
            ticket_root,
            read_path,
            live_path,
        },
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarkRead {
    pub(crate) csrf: String,
    pub(crate) id: Uuid,
}

pub async fn mark_read(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<MarkRead>,
) -> Result<Redirect, AppError> {
    let user = super::authorize(&app, &headers, &form.csrf).await?;
    let mut tx = app.pool.begin().await?;
    user.lock(&mut tx).await?;
    if !notifications::mark_read(&mut tx, user.account_id(), form.id).await? {
        return Err(AppError::NotFound);
    }
    tx.commit().await?;
    live::wake();
    Ok(Redirect::to(URL))
}
