use crate::{
    accounts::{self, NewSession},
    app::{App, Page, render, viewer},
    error::Failure,
    profiles, shell,
};
use axum::{
    Form, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use serde::Deserialize;
use uuid::Uuid;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/auth/login", get(login_page).post(login))
        .route("/auth/register", get(register_page).post(register))
        .route("/auth/logout", post(logout))
}

#[derive(Default, Deserialize)]
struct ReturnTo {
    #[serde(default)]
    next: String,
}

fn safe_next(value: &str) -> &str {
    match value {
        "/" | "/workspace" | "/workspace/profile" => value,
        _ if value
            .strip_prefix("/users/")
            .is_some_and(|id| id.len() == 36 && Uuid::parse_str(id).is_ok()) =>
        {
            value
        }
        _ => "/",
    }
}

fn auth_form(
    register: bool,
    csrf: String,
    next: &str,
    email: String,
    username: String,
    message: &str,
    status: StatusCode,
) -> Page {
    let title = if register {
        "Регистрация"
    } else {
        "Вход"
    };
    let mut chrome = shell::Chrome::new(title, "", &None);
    chrome.csrf = csrf;
    render(
        shell::Auth {
            chrome,
            register,
            message: message.into(),
            next: safe_next(next).into(),
            email,
            username,
        },
        status,
    )
}

async fn auth_page(app: App, headers: HeaderMap, next: String, register: bool) -> Page {
    if viewer(&app, &headers).await?.is_some() {
        return Ok(Redirect::to(safe_next(&next)).into_response());
    }
    let cookie_name = accounts::csrf_name(app.secure_cookies);
    let csrf = accounts::stored_cookie(&headers, cookie_name).unwrap_or_else(accounts::token);
    let mut response = auth_form(
        register,
        csrf.clone(),
        &next,
        String::new(),
        String::new(),
        "",
        StatusCode::OK,
    )?;
    response.headers_mut().append(
        header::SET_COOKIE,
        accounts::cookie_header(cookie_name, csrf, app.secure_cookies, 3600),
    );
    Ok(response)
}

async fn login_page(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<ReturnTo>,
) -> Page {
    auth_page(app, headers, query.next, false).await
}

async fn register_page(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<ReturnTo>,
) -> Page {
    auth_page(app, headers, query.next, true).await
}

#[derive(Deserialize)]
struct AuthForm {
    email: String,
    password: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    next: String,
    csrf: String,
}

async fn validate_auth_form(app: &App, headers: &HeaderMap, csrf: &str) -> Result<(), Failure> {
    if viewer(app, headers).await?.is_some() {
        return Err(Failure::Conflict);
    }
    let expected = accounts::stored_cookie(headers, accounts::csrf_name(app.secure_cookies))
        .ok_or(Failure::InvalidForm)?;
    if !accounts::matches_csrf(&expected, csrf) {
        return Err(Failure::Forbidden);
    }
    Ok(())
}

fn auth_error(form: AuthForm, register: bool, status: StatusCode, message: &str) -> Page {
    auth_form(
        register,
        form.csrf,
        &form.next,
        form.email,
        form.username,
        message,
        status,
    )
}

async fn login(State(app): State<App>, headers: HeaderMap, Form(form): Form<AuthForm>) -> Page {
    validate_auth_form(&app, &headers, &form.csrf).await?;
    let Some(email) = accounts::email(&form.email) else {
        return auth_error(
            form,
            false,
            StatusCode::UNPROCESSABLE_ENTITY,
            "Введи корректный email.",
        );
    };
    if form.password.is_empty() || form.password.len() > 1024 {
        return auth_error(
            form,
            false,
            StatusCode::UNPROCESSABLE_ENTITY,
            "Проверь длину пароля.",
        );
    }

    let credentials = accounts::credentials(&app.pool, &email).await?;
    let (id, hash) = credentials.map_or((None, None), |(id, hash)| (Some(id), Some(hash)));
    let matches = app.passwords.matches(form.password.clone(), hash).await?;
    let Some(id) = id.filter(|_| matches) else {
        return auth_error(
            form,
            false,
            StatusCode::UNPROCESSABLE_ENTITY,
            "Email или пароль не подошёл.",
        );
    };
    let new_session = NewSession::new();
    let mut connection = app.pool.acquire().await?;
    new_session.insert(&mut connection, id).await?;
    Ok(signed_in_response(&app, new_session, &form.next))
}

async fn register(State(app): State<App>, headers: HeaderMap, Form(form): Form<AuthForm>) -> Page {
    validate_auth_form(&app, &headers, &form.csrf).await?;
    let (Some(email), Some(username)) = (
        accounts::email(&form.email),
        accounts::username(&form.username),
    ) else {
        return auth_error(
            form,
            true,
            StatusCode::UNPROCESSABLE_ENTITY,
            "Проверь email и имя пользователя. Для имени подходят 3–24 латинские буквы, цифры и подчёркивания.",
        );
    };
    if form.password.chars().count() < 15 || form.password.len() > 1024 {
        return auth_error(
            form,
            true,
            StatusCode::UNPROCESSABLE_ENTITY,
            "Введи пароль длиной от 15 символов.",
        );
    }
    let hash = app.passwords.hash(form.password.clone()).await?;
    let new_session = NewSession::new();
    let id = Uuid::new_v4();
    let mut tx = app.pool.begin().await?;
    if let Err(error) = accounts::create(&mut tx, id, &email, &username, &hash).await {
        tx.rollback().await?;
        if error
            .as_database_error()
            .is_some_and(|error| error.is_unique_violation())
        {
            return auth_error(
                form,
                true,
                StatusCode::CONFLICT,
                "Этот email или имя пользователя уже используются.",
            );
        }
        return Err(error.into());
    }
    profiles::create(&mut tx, id, &username).await?;
    new_session.insert(&mut tx, id).await?;
    tx.commit().await?;
    Ok(signed_in_response(&app, new_session, &form.next))
}

fn signed_in_response(app: &App, session: NewSession, next: &str) -> Response {
    let mut response = Redirect::to(safe_next(next)).into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        accounts::cookie_header(
            accounts::session_name(app.secure_cookies),
            session.token,
            app.secure_cookies,
            NewSession::TTL_SECONDS,
        ),
    );
    response.headers_mut().append(
        header::SET_COOKIE,
        accounts::cookie_header(
            accounts::csrf_name(app.secure_cookies),
            String::new(),
            app.secure_cookies,
            0,
        ),
    );
    response
}

#[derive(Deserialize)]
struct CsrfForm {
    csrf: String,
}

async fn logout(State(app): State<App>, headers: HeaderMap, Form(form): Form<CsrfForm>) -> Page {
    let name = accounts::session_name(app.secure_cookies);
    let Some(token) = accounts::stored_cookie(&headers, name) else {
        return Ok(Redirect::to("/").into_response());
    };
    if let Some(actor) = accounts::resolve(&app.pool, &token).await? {
        if !accounts::matches_csrf(&actor.csrf, &form.csrf) {
            return Err(Failure::Forbidden);
        }
        accounts::revoke(&app.pool, &token).await?;
    }
    let mut response = Redirect::to("/").into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        accounts::cookie_header(name, String::new(), app.secure_cookies, 0),
    );
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::safe_next;

    #[test]
    fn only_known_internal_destinations_survive_login() {
        for target in [
            "/workspace",
            "/workspace/profile",
            "/users/d0950380-fd1f-4e51-8ea4-18b25ec2c887",
        ] {
            assert_eq!(safe_next(target), target);
        }
        for target in [
            "//elsewhere.test",
            "https://elsewhere.test/",
            "/%2fother",
            "/workspace?next=https://elsewhere.test/",
            "/auth/login",
            "/users/not-an-id",
            "/users/../workspace",
        ] {
            assert_eq!(safe_next(target), "/");
        }
    }
}
