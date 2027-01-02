use askama::Template;
use axum::{
    Form,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{Redirect, Response},
};
use nexus_people::notifications::preferences::{self, Preferences};
use serde::Deserialize;

use crate::{
    app::App,
    view::{self, AppError, Shell},
};

#[derive(Template)]
#[template(path = "pages/workspace/notification_preferences.html")]
struct Settings {
    shell: Shell,
    csrf: String,
    value: Preferences,
    saved: bool,
    email_available: bool,
}

#[derive(Deserialize)]
pub(crate) struct PageQuery {
    saved: Option<u8>,
}

pub(crate) async fn page(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<PageQuery>,
) -> Result<Response, AppError> {
    let (token, user) = crate::http::authenticate(&app, &headers).await?;
    let mut tx = app.pool.begin().await?;
    user.lock(&mut tx).await?;
    let value = preferences::get(&mut tx, user.account_id()).await?;
    tx.commit().await?;
    let shell = crate::http::member_shell(&app, &user, "notifications").await?;
    Ok(view::render(
        StatusCode::OK,
        Settings {
            shell,
            csrf: token.csrf(),
            value,
            saved: query.saved == Some(1),
            email_available: app.notification_email,
        },
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Checked {
    On,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SettingsForm {
    csrf: String,
    reply: Option<Checked>,
    closed: Option<Checked>,
    email_reply: Option<Checked>,
    email_closed: Option<Checked>,
}

pub(crate) async fn save(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<SettingsForm>,
) -> Result<Redirect, AppError> {
    let user = crate::http::authorize(&app, &headers, &form.csrf).await?;
    let mut tx = app.pool.begin().await?;
    user.lock(&mut tx).await?;
    let value = Preferences {
        reply: form.reply.is_some(),
        closed: form.closed.is_some(),
        email_reply: form.email_reply.is_some(),
        email_closed: form.email_closed.is_some(),
    };
    if !app.notification_email && (value.email_reply || value.email_closed) {
        let previous = preferences::get(&mut tx, user.account_id()).await?;
        if (value.email_reply && !previous.email_reply)
            || (value.email_closed && !previous.email_closed)
        {
            return Err(AppError::Invalid("Доставка писем сейчас недоступна."));
        }
    }
    preferences::set(&mut tx, user.account_id(), value).await?;
    tx.commit().await?;
    Ok(Redirect::to("/cabinet/notifications/preferences?saved=1"))
}
