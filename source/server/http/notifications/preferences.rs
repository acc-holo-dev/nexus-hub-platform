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
}

pub(crate) async fn save(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<SettingsForm>,
) -> Result<Redirect, AppError> {
    let user = crate::http::authorize(&app, &headers, &form.csrf).await?;
    let mut tx = app.pool.begin().await?;
    user.lock(&mut tx).await?;
    preferences::set(
        &mut tx,
        user.account_id(),
        Preferences {
            reply: form.reply.is_some(),
            closed: form.closed.is_some(),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Redirect::to("/cabinet/notifications/preferences?saved=1"))
}
