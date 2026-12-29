use crate::shell;
use askama::Template;
use axum::{
    http::{HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Response},
};

#[derive(Debug)]
pub enum Failure {
    InvalidForm,
    Conflict,
    NotFound,
    Forbidden,
    Busy,
    Store(sqlx::Error),
    Internal(anyhow::Error),
}

impl From<anyhow::Error> for Failure {
    fn from(error: anyhow::Error) -> Self {
        Self::Internal(error)
    }
}

impl From<sqlx::Error> for Failure {
    fn from(error: sqlx::Error) -> Self {
        Self::Store(error)
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Self::InvalidForm => (
                StatusCode::BAD_REQUEST,
                "Форма устарела. Обнови страницу и повтори действие.",
            ),
            Self::Conflict => (
                StatusCode::CONFLICT,
                "Состояние аккаунта изменилось. Обнови страницу.",
            ),
            Self::NotFound => (StatusCode::NOT_FOUND, "Такой страницы нет."),
            Self::Forbidden => (
                StatusCode::FORBIDDEN,
                "Эта форма недействительна для твоей сессии. Открой её заново.",
            ),
            Self::Busy => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Сервис сейчас занят. Повтори попытку через несколько секунд.",
            ),
            Self::Store(error) => {
                tracing::warn!(kind = %store_error_kind(&error), "database request failed");
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Данные временно недоступны. Повтори попытку позже.",
                )
            }
            Self::Internal(error) => {
                tracing::error!(kind = %error, "application operation failed");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Действие не завершилось. Повтори попытку позже.",
                )
            }
        };
        let page = shell::ErrorPage {
            chrome: shell::Chrome::new("Ошибка", "", &None),
            message: message.into(),
        };
        let mut response = match page.render() {
            Ok(html) => (status, Html(html)).into_response(),
            Err(_) => status.into_response(),
        };
        if status == StatusCode::SERVICE_UNAVAILABLE {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("2"));
        }
        response
    }
}

fn store_error_kind(error: &sqlx::Error) -> &'static str {
    match error {
        sqlx::Error::PoolTimedOut => "pool_timeout",
        sqlx::Error::PoolClosed => "pool_closed",
        sqlx::Error::Database(_) => "statement",
        _ => "connection_or_protocol",
    }
}
