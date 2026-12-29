use std::time::Instant;

use askama::Template;
use axum::{
    Router,
    body::Body,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    accounts::{self, Passwords, Viewer},
    error::Failure,
    profiles, shell,
};

#[derive(Clone)]
pub struct App {
    pub pool: PgPool,
    pub passwords: Passwords,
    pub secure_cookies: bool,
}

pub type Page = Result<Response, Failure>;

pub fn router(app: App) -> Router {
    Router::new()
        .route("/", get(home))
        .merge(accounts::http::routes())
        .route("/workspace", get(workspace))
        .merge(profiles::http::routes())
        .route("/assets/site.css", get(css))
        .route("/assets/shell.js", get(js))
        .route("/health/live", get(|| async { "ok\n" }))
        .route("/health/ready", get(ready))
        .fallback(|| async { Failure::NotFound })
        .layer(DefaultBodyLimit::max(16 * 1024))
        .layer(middleware::from_fn(response_policy))
        .with_state(app)
}

async fn response_policy(request: Request, next: Next) -> Response {
    let request_id = Uuid::new_v4();
    let method = request.method().clone();
    let path = request
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map_or_else(|| "<unmatched>".to_owned(), |path| path.as_str().to_owned());
    let started = Instant::now();
    let span = tracing::info_span!("http", %request_id, %method, %path);
    use tracing::Instrument;
    let mut response = next.run(request).instrument(span.clone()).await;
    response
        .headers_mut()
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("private, no-store"));
    response.headers_mut().insert(
        "x-request-id",
        HeaderValue::from_str(&request_id.to_string()).expect("valid UUID header"),
    );
    response.headers_mut().insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    response
        .headers_mut()
        .insert("referrer-policy", HeaderValue::from_static("same-origin"));
    response.headers_mut().insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
        "default-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'",
    ));
    tracing::info!(parent: &span, status = response.status().as_u16(), duration_ms = started.elapsed().as_millis() as u64, "request completed");
    response
}

pub fn render(template: impl Template, status: StatusCode) -> Page {
    let html = template.render().map_err(anyhow::Error::from)?;
    Ok((status, Html(html)).into_response())
}

pub async fn viewer(app: &App, headers: &HeaderMap) -> Result<Viewer, Failure> {
    let Some(token) = accounts::stored_cookie(headers, accounts::session_name(app.secure_cookies))
    else {
        return Ok(None);
    };
    Ok(accounts::resolve(&app.pool, &token).await?)
}

async fn home(State(app): State<App>, headers: HeaderMap) -> Page {
    let viewer = viewer(&app, &headers).await?;
    render(
        shell::Home {
            chrome: shell::Chrome::new("Главная", "home", &viewer),
        },
        StatusCode::OK,
    )
}

pub fn require_login(path: &'static str) -> Response {
    let location = format!("/auth/login?next={path}");
    Redirect::to(&location).into_response()
}

async fn workspace(State(app): State<App>, headers: HeaderMap) -> Page {
    let viewer = viewer(&app, &headers).await?;
    if viewer.is_none() {
        return Ok(require_login("/workspace"));
    }
    render(
        shell::Workspace {
            chrome: shell::Chrome::new("Личный кабинет", "workspace", &viewer),
        },
        StatusCode::OK,
    )
}

async fn ready(State(app): State<App>) -> Result<&'static str, Failure> {
    sqlx::query("SELECT 1").execute(&app.pool).await?;
    Ok("ok\n")
}

fn asset(content_type: &'static str, content: &'static [u8]) -> Response {
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "public, max-age=300"),
        ],
        Body::from(content),
    )
        .into_response()
}

async fn css() -> Response {
    asset(
        "text/css; charset=utf-8",
        include_bytes!("../web/assets/site.css"),
    )
}

async fn js() -> Response {
    asset(
        "text/javascript; charset=utf-8",
        include_bytes!("../web/assets/shell.js"),
    )
}
