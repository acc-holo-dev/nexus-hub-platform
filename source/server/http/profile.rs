use axum::{
    Form,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{Redirect, Response},
};
use serde::Deserialize;

use crate::{
    app::App,
    http::{authenticate, authorize},
    view::{self, AppError},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileForm {
    display_name: String,
    bio: String,
    show_bio: Option<String>,
    csrf: String,
}

pub async fn cabinet(State(app): State<App>, headers: HeaderMap) -> Result<Response, AppError> {
    let (token, principal) = authenticate(&app, &headers).await?;
    let profile = app.people.private_profile(&principal).await?;
    let sessions = app.people.sessions(&principal).await?;
    Ok(view::render(
        StatusCode::OK,
        view::Cabinet {
            profile,
            csrf: token.csrf(),
            sessions,
        },
    ))
}

pub async fn save(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<ProfileForm>,
) -> Result<Redirect, AppError> {
    let principal = authorize(&app, &headers, &form.csrf).await?;
    let show_bio = match form.show_bio.as_deref() {
        Some("yes") => true,
        None => false,
        Some(_) => return Err(AppError::Invalid("Некорректное значение видимости.")),
    };
    app.people
        .update_profile(&principal, &form.display_name, &form.bio, show_bio)
        .await?;
    Ok(Redirect::to("/cabinet"))
}

pub async fn public(
    State(app): State<App>,
    Path(username): Path<String>,
) -> Result<Response, AppError> {
    let profile = app
        .people
        .public_profile(&username)
        .await?
        .ok_or(AppError::NotFound)?;
    Ok(view::render(StatusCode::OK, view::Public { profile }))
}
