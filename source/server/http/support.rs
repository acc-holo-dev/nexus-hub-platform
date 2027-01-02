mod attachments;
mod guest;

use askama::Template;
use axum::{
    Form, Router,
    extract::{DefaultBodyLimit, Path, Query, Request, State},
    http::{HeaderMap, StatusCode},
    response::{Redirect, Response},
    routing::{get, post},
};
use nexus_foundation::{Page, Pagination};
use nexus_people::{
    identity::Principal,
    support::{self, Side, Thread, Ticket},
};
use serde::Deserialize;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::{
    app::App,
    view::{self, AppError, Shell},
};

impl From<support::Error> for AppError {
    fn from(error: support::Error) -> Self {
        match error {
            support::Error::Missing => Self::NotFound,
            support::Error::InvalidProof => Self::SupportProof,
            support::Error::Token(error) => error.into(),
            support::Error::Closed => Self::TicketClosed,
            support::Error::Quota => Self::TicketQuota,
            support::Error::AttachmentQuota => Self::AttachmentQuota,
            support::Error::Invalid(message) => Self::Invalid(message),
            support::Error::Database(error) => error.into(),
        }
    }
}

pub fn routes() -> Router<App> {
    Router::new()
        .merge(guest::routes())
        .route("/cabinet/tickets", get(customer_list).post(create))
        .route("/cabinet/tickets/{id}", get(customer_thread))
        .route(
            "/cabinet/tickets/{id}/reply",
            post(customer_reply).layer(DefaultBodyLimit::max(attachments::MAX_REQUEST)),
        )
        .route("/cabinet/tickets/{id}/files/{file}", get(customer_download))
        .route("/admin/support", get(staff_list))
        .route("/admin/support/{id}", get(staff_thread))
        .route("/admin/support/{id}/claim", post(claim))
        .route(
            "/admin/support/{id}/reply",
            post(staff_reply).layer(DefaultBodyLimit::max(attachments::MAX_REQUEST)),
        )
        .route("/admin/support/{id}/files/{file}", get(staff_download))
        .route("/admin/support/{id}/close", post(close))
        // Символ в URL-форме занимает до 12 байтов.
        .route_layer(DefaultBodyLimit::max(64 * 1024))
}

fn prefix(side: Side) -> &'static str {
    match side {
        Side::Customer => "/cabinet/tickets",
        Side::Staff => "/admin/support",
    }
}

fn section(side: Side) -> &'static str {
    match side {
        Side::Customer => "tickets",
        Side::Staff => "admin-support",
    }
}

async fn session_tx<'a>(
    app: &'a App,
    user: &Principal,
) -> Result<Transaction<'a, Postgres>, AppError> {
    let mut tx = app.pool.begin().await?;
    user.lock(&mut tx).await?;
    Ok(tx)
}

#[derive(Template)]
#[template(path = "pages/workspace/tickets.html")]
struct Tickets {
    shell: Shell,
    page: Page<Ticket>,
    staff: bool,
    root: &'static str,
    csrf: String,
}

async fn customer_list(
    State(app): State<App>,
    headers: HeaderMap,
    Query(page): Query<Pagination>,
) -> Result<Response, AppError> {
    list(app, headers, Side::Customer, page).await
}

async fn staff_list(
    State(app): State<App>,
    headers: HeaderMap,
    Query(page): Query<Pagination>,
) -> Result<Response, AppError> {
    list(app, headers, Side::Staff, page).await
}

async fn list(
    app: App,
    headers: HeaderMap,
    side: Side,
    page: Pagination,
) -> Result<Response, AppError> {
    let (token, user) = super::authenticate(&app, &headers).await?;
    let mut tx = session_tx(&app, &user).await?;
    let page = support::list(&mut tx, user.account_id(), side, page).await?;
    tx.commit().await?;
    let shell = super::member_shell(&app, &user, section(side)).await?;
    Ok(view::render(
        StatusCode::OK,
        Tickets {
            shell,
            page,
            staff: matches!(side, Side::Staff),
            root: prefix(side),
            csrf: token.csrf(),
        },
    ))
}

#[derive(Template)]
#[template(path = "pages/workspace/ticket.html")]
struct Conversation {
    shell: Shell,
    thread: Thread,
    staff: bool,
    guest: bool,
    root: &'static str,
    csrf: String,
}

async fn customer_thread(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(page): Query<Pagination>,
) -> Result<Response, AppError> {
    conversation(app, headers, Side::Customer, id, page).await
}

async fn staff_thread(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(page): Query<Pagination>,
) -> Result<Response, AppError> {
    conversation(app, headers, Side::Staff, id, page).await
}

async fn conversation(
    app: App,
    headers: HeaderMap,
    side: Side,
    id: Uuid,
    page: Pagination,
) -> Result<Response, AppError> {
    let (token, user) = super::authenticate(&app, &headers).await?;
    let mut tx = session_tx(&app, &user).await?;
    let thread = support::thread(&mut tx, user.account_id(), side, id, page).await?;
    tx.commit().await?;
    let shell = super::member_shell(&app, &user, section(side)).await?;
    Ok(view::render(
        StatusCode::OK,
        Conversation {
            shell,
            thread,
            staff: matches!(side, Side::Staff),
            guest: false,
            root: prefix(side),
            csrf: token.csrf(),
        },
    ))
}

#[derive(Deserialize)]
struct NewTicket {
    csrf: String,
    subject: String,
    body: String,
}

async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<NewTicket>,
) -> Result<Redirect, AppError> {
    let user = super::authorize(&app, &headers, &form.csrf).await?;
    let mut tx = session_tx(&app, &user).await?;
    let id = support::create(&mut tx, user.account_id(), &form.subject, &form.body).await?;
    tx.commit().await?;
    Ok(Redirect::to(&format!("{}/{id}", prefix(Side::Customer))))
}

async fn customer_reply(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    request: Request,
) -> Result<Redirect, AppError> {
    reply(app, Side::Customer, id, request).await
}

async fn staff_reply(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    request: Request,
) -> Result<Redirect, AppError> {
    reply(app, Side::Staff, id, request).await
}

async fn reply(app: App, side: Side, id: Uuid, request: Request) -> Result<Redirect, AppError> {
    let (token, user) = super::authenticate(&app, request.headers()).await?;
    let form = attachments::read(request, &token).await?;
    if !form.files.is_empty() {
        let mut tx = session_tx(&app, &user).await?;
        support::ensure_reply(&mut tx, user.account_id(), side, id).await?;
        tx.commit().await?;
    }
    let files = attachments::normalize(form.files).await?;
    let mut tx = session_tx(&app, &user).await?;
    support::reply(&mut tx, user.account_id(), side, id, &form.body, files).await?;
    tx.commit().await?;
    if matches!(side, Side::Staff) {
        crate::http::notifications::live::wake();
    }
    Ok(Redirect::to(&format!("{}/{id}", prefix(side))))
}

async fn customer_download(
    State(app): State<App>,
    headers: HeaderMap,
    Path((ticket, file)): Path<(Uuid, Uuid)>,
) -> Result<Response, AppError> {
    download(app, headers, Side::Customer, ticket, file).await
}

async fn staff_download(
    State(app): State<App>,
    headers: HeaderMap,
    Path((ticket, file)): Path<(Uuid, Uuid)>,
) -> Result<Response, AppError> {
    download(app, headers, Side::Staff, ticket, file).await
}

async fn download(
    app: App,
    headers: HeaderMap,
    side: Side,
    ticket: Uuid,
    file: Uuid,
) -> Result<Response, AppError> {
    let (_, user) = super::authenticate(&app, &headers).await?;
    let mut tx = session_tx(&app, &user).await?;
    let download = support::download(&mut tx, user.account_id(), side, ticket, file).await?;
    tx.commit().await?;
    Ok(attachments::response(download))
}

#[derive(Deserialize)]
struct Action {
    csrf: String,
}

async fn claim(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Form(form): Form<Action>,
) -> Result<Redirect, AppError> {
    let user = super::authorize(&app, &headers, &form.csrf).await?;
    let mut tx = session_tx(&app, &user).await?;
    support::claim(&mut tx, user.account_id(), id).await?;
    tx.commit().await?;
    Ok(Redirect::to(&format!("{}/{id}", prefix(Side::Staff))))
}

async fn close(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Form(form): Form<Action>,
) -> Result<Redirect, AppError> {
    let user = super::authorize(&app, &headers, &form.csrf).await?;
    let mut tx = session_tx(&app, &user).await?;
    support::close(&mut tx, user.account_id(), id).await?;
    tx.commit().await?;
    crate::http::notifications::live::wake();
    Ok(Redirect::to(&format!("{}/{id}", prefix(Side::Staff))))
}
