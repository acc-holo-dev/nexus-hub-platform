pub mod accounts;
pub mod admin;
pub mod checkout;
pub mod covers;
pub mod library;
pub mod payment;
pub mod profile;
pub mod resources;
pub mod support;

use axum::{
    http::{HeaderMap, HeaderValue, header},
    response::Response,
};
use nexus_people::identity::{Principal, Token};
use subtle::ConstantTimeEq;

use crate::{app::App, view::AppError};

pub const SESSION_COOKIE: &str = "nexus_session";
pub const FORM_COOKIE: &str = "nexus_form";

pub fn cookie(headers: &HeaderMap, name: &str) -> Option<Token> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|header| header.to_str().ok())
        .flat_map(|header| header.split(';'))
        .filter_map(|part| part.trim().split_once('='))
        .find_map(|(key, value)| (key == name).then(|| Token::parse(value)).flatten())
}

pub fn set_cookie(response: &mut Response, name: &str, token: Option<&Token>, age_seconds: u32) {
    set_scoped_cookie(response, name, token, age_seconds, "/");
}

fn set_scoped_cookie(
    response: &mut Response,
    name: &str,
    token: Option<&Token>,
    age_seconds: u32,
    path: &str,
) {
    let value = token.map(Token::encoded).unwrap_or_default();
    let raw =
        format!("{name}={value}; Path={path}; HttpOnly; SameSite=Strict; Max-Age={age_seconds}");
    if let Ok(header_value) = HeaderValue::from_str(&raw) {
        response
            .headers_mut()
            .append(header::SET_COOKIE, header_value);
    }
}

pub fn check_csrf(token: &Token, submitted: &str) -> Result<(), AppError> {
    let expected = token.csrf();
    if bool::from(expected.as_bytes().ct_eq(submitted.as_bytes())) {
        Ok(())
    } else {
        Err(AppError::Csrf)
    }
}

pub async fn authenticate(app: &App, headers: &HeaderMap) -> Result<(Token, Principal), AppError> {
    let token = cookie(headers, SESSION_COOKIE).ok_or(AppError::SignIn)?;
    let principal = app
        .people
        .principal(&token)
        .await?
        .ok_or(AppError::SignIn)?;
    Ok((token, principal))
}

pub async fn authorize(
    app: &App,
    headers: &HeaderMap,
    submitted: &str,
) -> Result<Principal, AppError> {
    let (token, principal) = authenticate(app, headers).await?;
    check_csrf(&token, submitted)?;
    Ok(principal)
}

use crate::view::Shell;

pub async fn member_shell(
    app: &App,
    principal: &Principal,
    section: &'static str,
) -> Result<Shell, AppError> {
    let roles = nexus_people::admin::roles(&app.pool, principal.account_id()).await?;
    Ok(Shell {
        username: Some(principal.username.clone()),
        moderator: roles.moderator,
        support_agent: roles.support,
        admin_owner: roles.owner,
        refund_reviewer: app.mock.is_some() && roles.reviewer,
        finance_owner: app.mock.is_some() && roles.finance,
        library: app.mock.is_some(),
        section,
    })
}

pub async fn shell(
    app: &App,
    headers: &HeaderMap,
    section: &'static str,
) -> Result<Shell, AppError> {
    match authenticate(app, headers).await {
        Ok((_, principal)) => member_shell(app, &principal, section).await,
        Err(AppError::SignIn) => Ok(Shell {
            section,
            ..Shell::default()
        }),
        Err(error) => Err(error),
    }
}
pub mod finance;
pub mod notifications;
pub mod payouts;
