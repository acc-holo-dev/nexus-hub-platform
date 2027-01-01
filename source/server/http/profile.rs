use axum::{
    Form,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
};
use nexus_foundation::Pagination;
use serde::Deserialize;

use crate::{
    app::App,
    http::{authenticate, authorize},
    view::{self, AppError},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileForm {
    version: i64,
    display_name: String,
    bio: String,
    show_bio: Option<String>,
    csrf: String,
}

pub async fn cabinet(
    State(app): State<App>,
    headers: HeaderMap,
    Query(page): Query<Pagination>,
) -> Result<Response, AppError> {
    let (token, principal) = authenticate(&app, &headers).await?;
    let profile = app.people.private_profile(&principal).await?;
    let sessions = app.people.sessions(&principal, page).await?;
    Ok(view::render(
        StatusCode::OK,
        view::Cabinet {
            shell: super::member_shell(&app, &principal, "cabinet").await?,
            submitted: None,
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
) -> Result<Response, AppError> {
    let principal = authorize(&app, &headers, &form.csrf).await?;
    let show_bio = match form.show_bio.as_deref() {
        Some("yes") => true,
        None => false,
        Some(_) => return Err(AppError::Invalid("Некорректное значение видимости.")),
    };
    if app
        .people
        .update_profile(
            &principal,
            &form.display_name,
            &form.bio,
            show_bio,
            form.version,
        )
        .await?
    {
        return Ok(Redirect::to("/cabinet").into_response());
    }
    let profile = app.people.private_profile(&principal).await?;
    Ok(view::render(
        StatusCode::CONFLICT,
        view::Cabinet {
            shell: super::member_shell(&app, &principal, "cabinet").await?,
            profile,
            submitted: Some(view::SubmittedProfile {
                display_name: form.display_name,
                bio: form.bio,
                show_bio,
            }),
            csrf: form.csrf,
            sessions: app
                .people
                .sessions(&principal, Pagination::default())
                .await?,
        },
    ))
}

pub async fn public(
    State(app): State<App>,
    Path(username): Path<String>,
    headers: HeaderMap,
    Query(page): Query<Pagination>,
) -> Result<Response, AppError> {
    let profile = app
        .people
        .public_profile(&username)
        .await?
        .ok_or(AppError::NotFound)?;
    let mut shell = super::shell(&app, &headers, "profile").await?;
    if shell.username.as_ref() == Some(&profile.username) {
        shell.section = "own-profile";
    }
    Ok(view::render(
        StatusCode::OK,
        view::Public {
            resources: app
                .resources
                .catalog(page, "", false, "", &profile.username)
                .await?,
            shell,
            profile,
        },
    ))
}
