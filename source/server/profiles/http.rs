use axum::{
    Form, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect},
    routing::get,
};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    accounts,
    app::{App, Page, render, require_login, viewer},
    error::Failure,
    profiles, shell,
};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/users/{id}", get(public_profile))
        .route("/workspace/profile", get(edit_page).post(edit_profile))
}

async fn public_profile(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Page {
    let id = Uuid::parse_str(&id).map_err(|_| Failure::NotFound)?;
    let viewer = viewer(&app, &headers).await?;
    let profile = profiles::public(&app.pool, id)
        .await?
        .ok_or(Failure::NotFound)?;
    let own = viewer.as_ref().is_some_and(|actor| actor.id == id);
    let active = if own { "profile" } else { "" };
    render(
        shell::Profile {
            chrome: shell::Chrome::new(&profile.display_name, active, &viewer),
            display_name: profile.display_name,
            username: profile.username,
            bio: profile.bio,
            own,
        },
        StatusCode::OK,
    )
}

async fn edit_page(State(app): State<App>, headers: HeaderMap) -> Page {
    let viewer = viewer(&app, &headers).await?;
    let Some(actor) = viewer.as_ref() else {
        return Ok(require_login("/workspace/profile"));
    };
    let profile = profiles::public(&app.pool, actor.id)
        .await?
        .ok_or(Failure::NotFound)?;
    render(
        shell::EditProfile {
            chrome: shell::Chrome::new("Редактирование профиля", "workspace", &viewer),
            display_name: profile.display_name,
            bio: profile.bio,
            message: String::new(),
        },
        StatusCode::OK,
    )
}

#[derive(Deserialize)]
struct ProfileForm {
    display_name: String,
    bio: String,
    csrf: String,
}

async fn edit_profile(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<ProfileForm>,
) -> Page {
    let viewer = viewer(&app, &headers).await?;
    let actor = viewer.as_ref().ok_or(Failure::Forbidden)?;
    if !accounts::matches_csrf(&actor.csrf, &form.csrf) {
        return Err(Failure::Forbidden);
    }
    let display = form.display_name.trim();
    let bio = form.bio.trim();
    if !(1..=48).contains(&display.chars().count())
        || display.chars().any(char::is_control)
        || bio.chars().count() > 500
    {
        return render(
            shell::EditProfile {
                chrome: shell::Chrome::new("Редактирование профиля", "workspace", &viewer),
                display_name: form.display_name,
                bio: form.bio,
                message: "Имя должно содержать от 1 до 48 символов, описание — до 500.".into(),
            },
            StatusCode::UNPROCESSABLE_ENTITY,
        );
    }
    if !profiles::update(&app.pool, actor.id, &actor.csrf, display, bio).await? {
        return Err(Failure::Conflict);
    }
    Ok(Redirect::to(&format!("/users/{}", actor.id)).into_response())
}
