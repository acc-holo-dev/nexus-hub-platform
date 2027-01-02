use axum::{
    Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use nexus_market::resources::Resources;
use nexus_people::identity::Identity;
use sqlx::PgPool;

use crate::{
    http::{accounts, admin, profile, resources},
    mailbox::Mailbox,
    storage::{MAX_ARCHIVE, Storage},
    view,
};

#[derive(Clone)]
pub struct App {
    pub mock: Option<crate::payments::Mock>,
    pub people: Identity,
    pub pool: PgPool,
    pub mailbox: Mailbox,
    pub notification_email: bool,
    pub resources: Resources,
    pub storage: Storage,
    pub origin: String,
    pub stream_shutdown: tokio::sync::watch::Receiver<bool>,
}

pub fn router(app: App, authority: String) -> Router {
    let boundary = Boundary {
        authority,
        origin: app.origin.clone(),
    };
    let router = Router::new();
    let router = if app.mock.is_some() {
        router
            .route(
                "/author/resources/{id}/mock-versions",
                post(resources::upload).layer(DefaultBodyLimit::max(MAX_ARCHIVE + 64 * 1024)),
            )
            .route(
                "/integrations/payments/mock/callback",
                post(crate::http::payment::callback),
            )
            .route("/cabinet/library", get(crate::http::library::library))
            .route("/cabinet/orders", get(crate::http::library::orders))
            .route("/admin/disputes", get(crate::flows::refund::queue))
            .route(
                "/cabinet/payouts",
                get(crate::http::payouts::page).post(crate::http::payouts::pay),
            )
            .route(
                "/cabinet/payout-destination",
                post(crate::http::payouts::destination),
            )
            .route("/admin/finance", get(crate::http::finance::page))
            .route("/admin/payouts", get(admin::payouts))
            .route(
                "/admin/finance/correct",
                post(crate::http::finance::correct),
            )
            .route("/admin/finance/export", post(crate::http::finance::export))
            .route("/market/mock", get(crate::http::checkout::offers))
            .route("/checkout", post(crate::http::checkout::buy))
            .route(
                "/cabinet/orders/{id}/refund",
                post(crate::flows::refund::claim),
            )
            .route(
                "/admin/disputes/{id}/resolve",
                post(crate::flows::refund::resolve),
            )
            .route("/cabinet/orders/{id}", get(crate::http::checkout::order))
    } else {
        router
    };
    router
        .route("/", get(home))
        .route("/health/ready", get(ready))
        .route("/assets/main.css", get(css))
        .route("/assets/shell.js", get(script))
        .route("/assets/notifications.js", get(notifications_script))
        .route(
            "/events/notifications",
            get(crate::http::notifications::live::account_events),
        )
        .route(
            "/register",
            get(accounts::register_form).post(accounts::register),
        )
        .route("/login", get(accounts::login_form).post(accounts::login))
        .route("/logout", post(accounts::logout))
        .route(
            "/account/verify",
            get(accounts::verification_form).post(accounts::verify),
        )
        .route("/cabinet", get(profile::cabinet))
        .route(
            "/cabinet/notifications",
            get(crate::http::notifications::list),
        )
        .route(
            "/cabinet/notifications/preferences",
            get(crate::http::notifications::preferences::page)
                .post(crate::http::notifications::preferences::save),
        )
        .route(
            "/cabinet/notifications/read",
            post(crate::http::notifications::mark_read),
        )
        .route("/cabinet/profile", post(profile::save))
        .route("/cabinet/sessions/{id}/revoke", post(accounts::revoke))
        .route("/profile/{username}", get(profile::public))
        .route("/market", get(resources::catalog))
        .route("/covers/{id}/{slot}", get(crate::http::covers::gallery))
        .route("/covers/{id}", get(crate::http::covers::show))
        .route("/resources/{id}", get(resources::published))
        .route("/resources/{id}/download", get(resources::latest))
        .route("/files/{id}", get(resources::by_version))
        .route(
            "/author/resources",
            get(resources::workshop).post(resources::create),
        )
        .route(
            "/author/resources/{id}",
            get(resources::draft).post(resources::edit),
        )
        .route(
            "/author/resources/{id}/versions",
            post(resources::upload).layer(DefaultBodyLimit::max(
                MAX_ARCHIVE + 4 * crate::http::covers::MAX_INPUT + 64 * 1024,
            )),
        )
        .route("/author/versions/{id}/revoke", post(resources::revoke))
        .merge(crate::http::support::routes())
        .route("/admin", get(admin::overview))
        .route("/admin/accounts", get(admin::accounts))
        .route(
            "/admin/accounts/{id}",
            get(admin::account).post(admin::change),
        )
        .route("/admin/audit", get(admin::audit))
        .route("/admin/moderation", get(resources::queue))
        .route(
            "/admin/moderation/{id}/archive",
            get(resources::moderator_archive),
        )
        .route("/admin/moderation/{id}/decision", post(resources::decide))
        .layer(DefaultBodyLimit::max(16 * 1024))
        .layer(middleware::from_fn_with_state(boundary, web_boundary))
        .with_state(app)
}

#[derive(Clone)]
struct Boundary {
    authority: String,
    origin: String,
}

async fn web_boundary(State(boundary): State<Boundary>, request: Request, next: Next) -> Response {
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok());
    let origin = request.headers().get(header::ORIGIN);
    let response = if host != Some(boundary.authority.as_str()) {
        (
            StatusCode::BAD_REQUEST,
            "Откройте адрес, который указан при запуске NEXUS HUB.",
        )
            .into_response()
    } else if request.method() == Method::POST
        && origin.is_some_and(|o| o.as_bytes() != boundary.origin.as_bytes())
    {
        view::AppError::Csrf.into_response()
    } else {
        next.run(request).await
    };
    let mut response = response;
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        // Браузер должен сохранить Origin для POST, а URL с кодом не передавать целиком.
        (header::REFERRER_POLICY, "strict-origin"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'self'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'",
        ),
    ] {
        response
            .headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    response
}

async fn home(State(app): State<App>, headers: HeaderMap) -> Result<Response, view::AppError> {
    let shell = crate::http::shell(&app, &headers, "home").await?;
    let latest = app.resources.latest_free().await?;
    Ok(view::render(StatusCode::OK, view::Home { shell, latest }))
}

async fn script() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../web/scripts/shell.js"),
    )
}

async fn notifications_script() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../web/scripts/notifications.js"),
    )
}

async fn ready(State(app): State<App>) -> StatusCode {
    if matches!(
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            sqlx::query("SELECT 1").execute(&app.pool)
        )
        .await,
        Ok(Ok(_))
    ) {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    }
}

async fn css() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("../web/styles/main.css"),
    )
}
