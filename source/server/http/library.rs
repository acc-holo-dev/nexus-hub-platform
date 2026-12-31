use crate::{
    app::App,
    view::{self, AppError, Shell},
};
use askama::Template;
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
};
use uuid::Uuid;

#[derive(Template)]
#[template(path = "pages/workspace/library.html")]
struct Library {
    shell: Shell,
    items: Vec<(Uuid, String, String)>,
}

pub async fn library(State(app): State<App>, headers: HeaderMap) -> Result<Response, AppError> {
    let (_, user) = super::authenticate(&app, &headers).await?;
    let items = nexus_market::commerce::entitlements::library(&app.pool, user.account_id()).await?;
    Ok(view::render(
        StatusCode::OK,
        Library {
            shell: super::member_shell(&app, &user, "cabinet").await?,
            items,
        },
    ))
}
