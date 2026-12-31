use crate::{app::App, flows::complete_order, view::AppError};
use axum::{Form, extract::State, http::StatusCode};
use serde::Deserialize;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Notification {
    event_id: Uuid,
}

pub async fn callback(
    State(app): State<App>,
    Form(message): Form<Notification>,
) -> Result<StatusCode, AppError> {
    complete_order::apply(&app.pool, message.event_id).await?;
    Ok(StatusCode::NO_CONTENT)
}
