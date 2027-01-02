use askama::Template;
use axum::{
    http::StatusCode,
    response::{Html, IntoResponse, Redirect, Response},
};
use nexus_foundation::Page;
use nexus_market::resources::{
    AuthorResource, AuthorStats, Error as MarketError, Resource, ReviewItem, Version,
};
use nexus_people::identity::{IdentityError, PrivateProfile, PublicProfile, SessionInfo};

#[derive(Template)]
#[template(path = "pages/home.html")]
pub struct Home {
    pub shell: Shell,
    pub latest: Vec<Resource>,
}

#[derive(Default)]
pub struct Shell {
    pub username: Option<String>,
    pub moderator: bool,
    pub support_agent: bool,
    pub admin_owner: bool,
    pub refund_reviewer: bool,
    pub finance_owner: bool,
    pub library: bool,
    pub section: &'static str,
}

impl Shell {
    pub fn administration(&self) -> bool {
        self.admin_owner
            || self.moderator
            || self.support_agent
            || self.refund_reviewer
            || self.finance_owner
    }
}

pub struct SubmittedProfile {
    pub display_name: String,
    pub bio: String,
    pub show_bio: bool,
}

#[derive(Template)]
#[template(path = "pages/accounts/auth.html")]
pub struct Auth {
    pub shell: Shell,
    pub title: &'static str,
    pub step: &'static str,
    pub csrf: String,
    pub confirmation: Option<String>,
    pub local_mail: bool,
}

impl Auth {
    pub fn register() -> Self {
        Self {
            title: "Создать аккаунт",
            shell: Shell::default(),
            step: "register",
            csrf: String::new(),
            confirmation: None,
            local_mail: false,
        }
    }

    pub fn login() -> Self {
        Self {
            title: "Вход",
            shell: Shell::default(),
            step: "login",
            csrf: String::new(),
            confirmation: None,
            local_mail: false,
        }
    }

    pub fn verify(confirmation: Option<String>) -> Self {
        Self {
            title: "Подтверждение почты",
            shell: Shell::default(),
            step: "verify",
            csrf: String::new(),
            confirmation,
            local_mail: false,
        }
    }
}

#[derive(Template)]
#[template(path = "pages/workspace/profile.html")]
pub struct Cabinet {
    pub shell: Shell,
    pub profile: PrivateProfile,
    pub csrf: String,
    pub submitted: Option<SubmittedProfile>,
    pub sessions: Page<SessionInfo>,
}

impl Cabinet {
    fn fields(&self) -> (&str, &str, bool) {
        if let Some(draft) = &self.submitted {
            (&draft.display_name, &draft.bio, draft.show_bio)
        } else {
            (
                &self.profile.display_name,
                &self.profile.bio,
                self.profile.show_bio,
            )
        }
    }
}

#[derive(Template)]
#[template(path = "pages/accounts/profile.html")]
pub struct Public {
    pub resources: Page<nexus_market::resources::Listing>,
    pub shell: Shell,
    pub profile: PublicProfile,
}

#[derive(Template)]
#[template(path = "pages/errors/problem.html")]
struct Problem {
    pub shell: Shell,
    message: &'static str,
}

#[derive(Template)]
#[template(path = "pages/workspace/resources.html")]
pub struct Workshop {
    pub categories: [(&'static str, &'static str); 6],
    pub shell: Shell,
    pub csrf: String,
    pub resources: Page<AuthorResource>,
    pub stats: AuthorStats,
    pub mock: bool,
}

#[derive(Template)]
#[template(path = "pages/workspace/resource.html")]
pub struct Draft {
    pub mock: bool,
    pub shell: Shell,
    pub resource: AuthorResource,
    pub categories: [(&'static str, &'static str); 6],
    pub versions: Page<Version>,
    pub csrf: String,
}

#[derive(Template)]
#[template(path = "pages/administration/moderation.html")]
pub struct Queue {
    pub shell: Shell,
    pub resources: Page<ReviewItem>,
    pub csrf: String,
}

#[derive(Template)]
#[template(path = "pages/marketplace/catalog.html")]
pub struct Catalog {
    pub categories: [(&'static str, &'static str); 6],
    pub category: String,
    pub mock: bool,
    pub shell: Shell,
    pub resources: Page<nexus_market::resources::Listing>,
    pub query: String,
    pub encoded: String,
    pub oldest: bool,
}

#[derive(Template)]
#[template(path = "pages/marketplace/resource.html")]
pub struct Published {
    pub slots: Vec<i16>,
    pub history: Vec<(String, bool, String, String)>,
    pub shell: Shell,
    pub resource: nexus_market::resources::Listing,
}

pub enum AppError {
    SignIn,
    NotFound,
    Csrf,
    Credentials,
    Conflict,
    Invalid(&'static str),
    InvalidConfirmation,
    Busy,
    Store,
    Mailbox,
    Forbidden,
    TooLarge,
    UploadTimeout,
    PayoutConflict,
    RefundConflict,
    CheckoutConflict,
    PublicationConflict,
    AdminConflict,
    TicketClosed,
    TicketQuota,
    AttachmentSize,
    AttachmentQuota,
    SupportProof,
    AdminUnknown,
    Quota,
    Archive,
    PaymentUnknown,
    CommitUnknown,
}

impl From<sqlx::Error> for AppError {
    fn from(_: sqlx::Error) -> Self {
        Self::Store
    }
}

impl From<IdentityError> for AppError {
    fn from(error: IdentityError) -> Self {
        match error {
            IdentityError::Invalid(message) => Self::Invalid(message),
            IdentityError::Conflict => Self::Conflict,
            IdentityError::Credentials => Self::Credentials,
            IdentityError::InvalidConfirmation => Self::InvalidConfirmation,
            IdentityError::SessionExpired => Self::SignIn,
            IdentityError::SessionMissing => Self::NotFound,
            IdentityError::Busy => Self::Busy,
            IdentityError::Store(_) | IdentityError::Crypto => Self::Store,
        }
    }
}

impl From<MarketError> for AppError {
    fn from(error: MarketError) -> Self {
        match error {
            MarketError::Invalid(message) => Self::Invalid(message),
            MarketError::NotFound => Self::NotFound,
            MarketError::Forbidden => Self::Forbidden,
            MarketError::Conflict => Self::PublicationConflict,
            MarketError::Quota => Self::Quota,
            MarketError::CapacityUnavailable | MarketError::Database(_) => Self::Store,
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Self::SignIn => return Redirect::to("/login").into_response(),
            Self::NotFound => (StatusCode::NOT_FOUND, "Страница или запись не найдена."),
            Self::Csrf => (
                StatusCode::FORBIDDEN,
                "Обновите страницу и повторите действие.",
            ),
            Self::Credentials => (StatusCode::UNAUTHORIZED, "Логин или пароль неверен."),
            Self::Conflict => (
                StatusCode::CONFLICT,
                "Аккаунт с такими данными создать не удалось. Попробуйте войти или используйте другие данные.",
            ),
            Self::Invalid(message) => (StatusCode::UNPROCESSABLE_ENTITY, message),
            Self::InvalidConfirmation => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "Ссылка истекла или уже использована. Войдите, чтобы запросить новую ссылку для неподтверждённого аккаунта.",
            ),
            Self::Busy => (
                StatusCode::TOO_MANY_REQUESTS,
                "Слишком много одновременных запросов. Повторите через несколько секунд.",
            ),
            Self::Store => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Данные временно недоступны. Проверьте подключение PostgreSQL.",
            ),
            Self::Forbidden => (
                StatusCode::FORBIDDEN,
                "Для операции нужны права модерации. Собственную версию одобрять нельзя.",
            ),
            Self::TooLarge => (
                StatusCode::PAYLOAD_TOO_LARGE,
                "ZIP не должен превышать 16 МиБ.",
            ),
            Self::UploadTimeout => (
                StatusCode::REQUEST_TIMEOUT,
                "Загрузка заняла больше 60 секунд. Попробуйте ещё раз.",
            ),
            Self::PayoutConflict => (
                StatusCode::CONFLICT,
                "Операция недоступна. Проверьте сумму, реквизиты и статус выплаты.",
            ),
            Self::RefundConflict => (
                StatusCode::CONFLICT,
                "Проверьте доступную сумму и состояние спора.",
            ),
            Self::CheckoutConflict => (
                StatusCode::CONFLICT,
                "Предложение изменилось или ключ уже использован с другими условиями. Откройте каталог заново.",
            ),
            Self::AdminUnknown => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Проверьте карточку аккаунта и журнал перед повтором. Запись могла сохраниться.",
            ),
            Self::TicketClosed => (
                StatusCode::CONFLICT,
                "Обращение закрыто. Для нового вопроса создайте обращение.",
            ),
            Self::SupportProof => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "Ссылка поддержки просрочена или уже использована. Вернитесь в раздел поддержки.",
            ),
            Self::AttachmentSize => (
                StatusCode::PAYLOAD_TOO_LARGE,
                "Размер одного вложения ограничен 1 МиБ.",
            ),
            Self::AttachmentQuota => (
                StatusCode::CONFLICT,
                "Превышен лимит вложений. До 3 за ответ, до 20 файлов и 10 МиБ на обращение.",
            ),
            Self::TicketQuota => (
                StatusCode::TOO_MANY_REQUESTS,
                "Достигнут лимит новых обращений. Повторите позже.",
            ),
            Self::AdminConflict => (
                StatusCode::CONFLICT,
                "Права уже изменились. Откройте актуальную карточку аккаунта.",
            ),
            Self::PublicationConflict => (
                StatusCode::CONFLICT,
                "Состояние версии изменилось или уже есть версия на проверке.",
            ),
            Self::Quota => (
                StatusCode::CONFLICT,
                "Недостаточно места для загрузки. Обратитесь к администратору хранилища.",
            ),
            Self::PaymentUnknown => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Не удалось подтвердить запись операции. Проверьте библиотеку и повторите исходный запрос с тем же ключом.",
            ),
            Self::CommitUnknown => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Подтверждение загрузки не получено. Обновите список версий перед повторной отправкой.",
            ),
            Self::Archive => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Файл временно недоступен. Проверьте приватное хранилище.",
            ),
            Self::Mailbox => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Не удалось отправить письмо. Повторите попытку позже.",
            ),
        };
        let mut response = render(
            status,
            Problem {
                shell: Shell::default(),
                message,
            },
        );
        if status == StatusCode::TOO_MANY_REQUESTS {
            response.headers_mut().insert(
                axum::http::header::RETRY_AFTER,
                axum::http::HeaderValue::from_static("2"),
            );
        }
        response
    }
}

pub fn render(status: StatusCode, template: impl Template) -> Response {
    match template.render() {
        Ok(markup) => (status, Html(markup)).into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Не удалось открыть страницу.",
        )
            .into_response(),
    }
}
