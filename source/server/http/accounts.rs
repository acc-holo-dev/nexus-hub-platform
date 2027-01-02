use axum::{
    Form,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
};
use nexus_people::identity::{Login, PendingConfirmation, Token};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    app::App,
    http::{FORM_COOKIE, SESSION_COOKIE, authorize, check_csrf, cookie, set_cookie},
    view::{self, AppError},
};

const SESSION_AGE: u32 = 30 * 24 * 60 * 60;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterForm {
    username: String,
    email: String,
    password: String,
    csrf: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginForm {
    login: String,
    password: String,
    csrf: String,
}

#[derive(Deserialize)]
pub struct VerificationQuery {
    token: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyForm {
    token: String,
    csrf: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionForm {
    csrf: String,
}

pub async fn register_form(
    State(app): State<App>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    anonymous_page(&app, &headers, view::Auth::register()).await
}

pub async fn login_form(State(app): State<App>, headers: HeaderMap) -> Result<Response, AppError> {
    anonymous_page(&app, &headers, view::Auth::login()).await
}

pub async fn verification_form(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<VerificationQuery>,
) -> Result<Response, AppError> {
    let token = query
        .token
        .as_deref()
        .and_then(Token::parse)
        .map(|token| token.encoded());
    anonymous_page(&app, &headers, view::Auth::verify(token)).await
}

pub async fn register(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<RegisterForm>,
) -> Result<Response, AppError> {
    anonymous_csrf(&headers, &form.csrf)?;
    let confirmation = app
        .people
        .register(&form.username, &form.email, form.password)
        .await?;
    deliver(&app, confirmation).await?;
    Ok(Redirect::to("/account/verify").into_response())
}

pub async fn verify(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<VerifyForm>,
) -> Result<Redirect, AppError> {
    anonymous_csrf(&headers, &form.csrf)?;
    let token = Token::parse(&form.token).ok_or(AppError::InvalidConfirmation)?;
    app.people.confirm_email(&token).await?;
    Ok(Redirect::to("/login"))
}

pub async fn login(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<LoginForm>,
) -> Result<Response, AppError> {
    anonymous_csrf(&headers, &form.csrf)?;
    let result = app.people.login(&form.login, form.password).await?;
    match result {
        Login::Session(token) => {
            if let Some(old) = cookie(&headers, SESSION_COOKIE)
                && let Some(principal) = app.people.principal(&old).await?
            {
                app.people.revoke(&principal, principal.session_id).await?;
            }
            let mut response = Redirect::to("/cabinet").into_response();
            set_cookie(&mut response, SESSION_COOKIE, Some(&token), SESSION_AGE);
            set_cookie(&mut response, FORM_COOKIE, None, 0);
            Ok(response)
        }
        Login::NeedsConfirmation(confirmation) => {
            if let Some(confirmation) = confirmation {
                deliver(&app, confirmation).await?;
            }
            Ok(Redirect::to("/account/verify").into_response())
        }
    }
}

pub async fn logout(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<SessionForm>,
) -> Result<Response, AppError> {
    let principal = authorize(&app, &headers, &form.csrf).await?;
    app.people.revoke(&principal, principal.session_id).await?;
    let mut response = Redirect::to("/").into_response();
    set_cookie(&mut response, SESSION_COOKIE, None, 0);
    Ok(response)
}

pub async fn revoke(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Form(form): Form<SessionForm>,
) -> Result<Response, AppError> {
    let principal = authorize(&app, &headers, &form.csrf).await?;
    app.people.revoke(&principal, id).await?;
    let mut response = Redirect::to("/cabinet").into_response();
    if principal.session_id == id {
        set_cookie(&mut response, SESSION_COOKIE, None, 0);
    }
    Ok(response)
}

async fn anonymous_page(
    app: &App,
    headers: &HeaderMap,
    mut page: view::Auth,
) -> Result<Response, AppError> {
    page.shell = super::shell(app, headers, page.step).await?;
    let previous = cookie(headers, FORM_COOKIE);
    let issue_cookie = previous.is_none();
    let token = match previous {
        Some(token) => token,
        None => Token::generate()?,
    };
    page.csrf = token.csrf();
    page.local_mail = app.mailbox.is_local();
    let mut response = view::render(StatusCode::OK, page);
    if issue_cookie {
        set_cookie(&mut response, FORM_COOKIE, Some(&token), 30 * 60);
    }
    Ok(response)
}

fn anonymous_csrf(headers: &HeaderMap, submitted: &str) -> Result<(), AppError> {
    let token = cookie(headers, FORM_COOKIE).ok_or(AppError::Csrf)?;
    check_csrf(&token, submitted)
}

async fn deliver(app: &App, confirmation: PendingConfirmation) -> Result<(), AppError> {
    app.mailbox
        .deliver(&app.origin, &confirmation)
        .await
        .map_err(|_| AppError::Mailbox)?;
    confirmation.commit().await?;
    Ok(())
}
