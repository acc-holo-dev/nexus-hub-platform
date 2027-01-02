use askama::Template;
use axum::{
    Form, Router,
    extract::{DefaultBodyLimit, Path, Query, Request, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use nexus_foundation::Pagination;
use nexus_people::{identity::Token, support::guest};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    app::App,
    http::{
        FORM_COOKIE, check_csrf, cookie, notifications::live, set_cookie, set_scoped_cookie, shell,
    },
    view::{self, AppError, Shell},
};

use super::{Conversation, attachments};

const GUEST_COOKIE: &str = "nexus_support";
const ROOT: &str = "/support/tickets";

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/support", get(form))
        .route(ROOT, post(submit))
        .route("/support/pending", get(pending))
        .route("/support/verify", get(verify_form).post(confirm))
        .route("/support/access", get(access_form).post(recover))
        .route("/support/tickets/{id}", get(thread))
        .route(
            "/support/tickets/{id}/notifications/events",
            get(notification_events),
        )
        .route(
            "/support/tickets/{id}/notifications",
            get(notification_feed),
        )
        .route(
            "/support/tickets/{id}/notifications/read",
            post(mark_notification),
        )
        .route(
            "/support/tickets/{id}/reply",
            post(reply).layer(DefaultBodyLimit::max(attachments::MAX_REQUEST)),
        )
        .route("/support/tickets/{id}/files/{file}", get(download))
}

#[derive(Template)]
#[template(path = "pages/workspace/support.html")]
struct GuestPage {
    shell: Shell,
    step: &'static str,
    csrf: String,
    proof: Option<String>,
    minutes: u32,
    local_mail: bool,
}

async fn page(
    app: App,
    headers: HeaderMap,
    step: &'static str,
    proof: Option<String>,
) -> Result<Response, AppError> {
    let shell = shell(&app, &headers, "support").await?;
    if step == "form" && shell.username.is_some() {
        return Ok(Redirect::to("/cabinet/tickets").into_response());
    }
    let previous = cookie(&headers, FORM_COOKIE);
    let issue_cookie = previous.is_none();
    let token = match previous {
        Some(token) => token,
        None => Token::generate()?,
    };
    let mut response = view::render(
        StatusCode::OK,
        GuestPage {
            shell,
            step,
            csrf: token.csrf(),
            proof,
            minutes: guest::PROOF_MINUTES,
            local_mail: app.mailbox.is_local(),
        },
    );
    if issue_cookie {
        set_cookie(&mut response, FORM_COOKIE, Some(&token), 30 * 60);
    }
    Ok(response)
}

async fn form(State(app): State<App>, headers: HeaderMap) -> Result<Response, AppError> {
    page(app, headers, "form", None).await
}

async fn pending(State(app): State<App>, headers: HeaderMap) -> Result<Response, AppError> {
    page(app, headers, "pending", None).await
}

async fn access_form(State(app): State<App>, headers: HeaderMap) -> Result<Response, AppError> {
    page(app, headers, "access", None).await
}

#[derive(Deserialize)]
struct Verification {
    token: Option<String>,
}

async fn verify_form(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<Verification>,
) -> Result<Response, AppError> {
    let proof = query
        .token
        .as_deref()
        .and_then(Token::parse)
        .map(|token| token.encoded());
    page(app, headers, "verify", proof).await
}

fn form_csrf(headers: &HeaderMap, proof: &str) -> Result<(), AppError> {
    let token = cookie(headers, FORM_COOKIE).ok_or(AppError::Csrf)?;
    check_csrf(&token, proof)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Submission {
    csrf: String,
    email: String,
    subject: String,
    body: String,
}

async fn submit(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<Submission>,
) -> Result<Redirect, AppError> {
    form_csrf(&headers, &form.csrf)?;
    let mut tx = app.pool.begin().await?;
    let message = guest::submit(&mut tx, &form.email, &form.subject, &form.body).await?;
    app.mailbox
        .deliver_support(&app.origin, &message)
        .await
        .map_err(|_| AppError::Mailbox)?;
    tx.commit().await?;
    Ok(Redirect::to("/support/pending"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Access {
    csrf: String,
    number: Uuid,
    email: String,
}

async fn recover(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<Access>,
) -> Result<Redirect, AppError> {
    form_csrf(&headers, &form.csrf)?;
    let mut tx = app.pool.begin().await?;
    if let Some(message) = guest::recover(&mut tx, form.number, &form.email).await?
        && app
            .mailbox
            .deliver_support(&app.origin, &message)
            .await
            .is_err()
    {
        // Ответ при сбое не раскрывает, совпали ли номер и адрес.
        return Ok(Redirect::to("/support/pending"));
    }
    tx.commit().await?;
    Ok(Redirect::to("/support/pending"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirmation {
    csrf: String,
    token: String,
}

async fn confirm(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<Confirmation>,
) -> Result<Response, AppError> {
    form_csrf(&headers, &form.csrf)?;
    let proof = Token::parse(&form.token).ok_or(AppError::SupportProof)?;
    let mut tx = app.pool.begin().await?;
    let (id, session) = guest::confirm(&mut tx, &proof).await?;
    tx.commit().await?;
    let path = format!("{ROOT}/{id}");
    let mut response = Redirect::to(&path).into_response();
    set_scoped_cookie(
        &mut response,
        GUEST_COOKIE,
        Some(&session),
        guest::SESSION_SECONDS,
        &path,
    );
    Ok(response)
}

async fn thread(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(page): Query<Pagination>,
) -> Result<Response, AppError> {
    let session = cookie(&headers, GUEST_COOKIE).ok_or(AppError::NotFound)?;
    let mut tx = app.pool.begin().await?;
    let thread = guest::thread(&mut tx, id, &session, page).await?;
    tx.commit().await?;
    let shell = shell(&app, &headers, "support").await?;
    Ok(view::render(
        StatusCode::OK,
        Conversation {
            shell,
            thread,
            staff: false,
            guest: true,
            root: ROOT,
            csrf: session.csrf(),
        },
    ))
}

async fn reply(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    request: Request,
) -> Result<Redirect, AppError> {
    let session = cookie(request.headers(), GUEST_COOKIE).ok_or(AppError::NotFound)?;
    let form = attachments::read(request, &session).await?;
    if !form.files.is_empty() {
        let mut tx = app.pool.begin().await?;
        guest::ensure_reply(&mut tx, id, &session).await?;
        tx.commit().await?;
    }
    let files = attachments::normalize(form.files).await?;
    let mut tx = app.pool.begin().await?;
    guest::reply(&mut tx, id, &session, &form.body, files).await?;
    tx.commit().await?;
    Ok(Redirect::to(&format!("{ROOT}/{id}")))
}

async fn download(
    State(app): State<App>,
    headers: HeaderMap,
    Path((ticket, file)): Path<(Uuid, Uuid)>,
) -> Result<Response, AppError> {
    let session = cookie(&headers, GUEST_COOKIE).ok_or(AppError::NotFound)?;
    let mut tx = app.pool.begin().await?;
    let download = guest::download(&mut tx, ticket, &session, file).await?;
    tx.commit().await?;
    Ok(attachments::response(download))
}

async fn notification_events(
    State(app): State<App>,
    headers: HeaderMap,
    Path(ticket): Path<Uuid>,
) -> Result<Response, AppError> {
    let session = cookie(&headers, GUEST_COOKIE).ok_or(AppError::NotFound)?;
    live::respond(app, live::Subscriber::Guest { ticket, session }).await
}

async fn notification_feed(
    State(app): State<App>,
    headers: HeaderMap,
    Path(ticket): Path<Uuid>,
    Query(page): Query<Pagination>,
) -> Result<Response, AppError> {
    let session = cookie(&headers, GUEST_COOKIE).ok_or(AppError::NotFound)?;
    let mut tx = app.pool.begin().await?;
    let feed = nexus_people::notifications::for_guest(&mut tx, ticket, &session, page).await?;
    tx.commit().await?;
    let shell = if live::passive_request(&headers) {
        match live::account(&app, &headers).await {
            Ok((_, user)) => crate::http::member_shell(&app, &user, "support").await?,
            Err(AppError::SignIn) => Shell {
                section: "support",
                ..Shell::default()
            },
            Err(error) => return Err(error),
        }
    } else {
        shell(&app, &headers, "support").await?
    };
    Ok(crate::http::notifications::render(
        shell,
        feed,
        session.csrf(),
        Some(ticket),
    ))
}

async fn mark_notification(
    State(app): State<App>,
    headers: HeaderMap,
    Path(ticket): Path<Uuid>,
    Form(form): Form<crate::http::notifications::MarkRead>,
) -> Result<Redirect, AppError> {
    let session = cookie(&headers, GUEST_COOKIE).ok_or(AppError::NotFound)?;
    check_csrf(&session, &form.csrf)?;
    let mut tx = app.pool.begin().await?;
    if !nexus_people::notifications::mark_guest_read(&mut tx, ticket, &session, form.id).await? {
        return Err(AppError::NotFound);
    }
    tx.commit().await?;
    live::wake();
    Ok(Redirect::to(&format!("{ROOT}/{ticket}/notifications")))
}
