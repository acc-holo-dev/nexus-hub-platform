use std::time::Duration;

use axum::{
    Form,
    body::Bytes,
    extract::{Multipart, Path, Query, State, multipart::MultipartError},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use nexus_foundation::Pagination;
use nexus_market::resources::Review;
use serde::Deserialize;
use tokio::sync::OwnedSemaphorePermit;
use uuid::Uuid;

const UPLOAD_TIMEOUT: Duration = Duration::from_secs(60);

use crate::{
    app::App,
    http::{authenticate, authorize, check_csrf},
    storage::MAX_ARCHIVE,
    view::{self, AppError, Catalog, Draft, Published, Queue, Workshop},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Create {
    csrf: String,
    title: String,
    description: String,
    #[serde(default = "default_category")]
    category: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    csrf: String,
    decision: String,
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revoke {
    csrf: String,
    reason: String,
}

fn default_category() -> String {
    "other".into()
}

pub async fn workshop(
    State(app): State<App>,
    headers: HeaderMap,
    Query(page): Query<Pagination>,
) -> Result<Response, AppError> {
    let (token, principal) = authenticate(&app, &headers).await?;
    let owner = principal.account_id();
    Ok(view::render(
        StatusCode::OK,
        Workshop {
            categories: nexus_market::resources::CATEGORIES,
            csrf: token.csrf(),
            resources: app.resources.author_resources(owner, page).await?,
            stats: app.resources.author_stats(owner).await?,
            mock: app.mock.is_some(),
            shell: super::member_shell(&app, &principal, "workshop").await?,
        },
    ))
}

pub async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<Create>,
) -> Result<Redirect, AppError> {
    let principal = authorize(&app, &headers, &form.csrf).await?;
    let mut transaction = app.pool.begin().await.map_err(|_| AppError::Store)?;
    principal.lock(&mut transaction).await?;
    let id = app
        .resources
        .create(
            &mut transaction,
            principal.account_id(),
            &form.title,
            &form.description,
        )
        .await?;
    app.resources
        .classify(&mut transaction, id, &form.category)
        .await?;
    transaction.commit().await.map_err(|_| AppError::Store)?;
    Ok(Redirect::to(&format!("/author/resources/{id}")))
}

pub async fn draft(
    Query(page): Query<Pagination>,
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Response, AppError> {
    let (token, principal) = authenticate(&app, &headers).await?;
    let owner = principal.account_id();
    let resource = app.resources.author_resource(owner, id).await?;
    let versions = app.resources.versions(owner, id, page).await?;
    Ok(view::render(
        StatusCode::OK,
        Draft {
            mock: app.mock.is_some(),
            shell: super::member_shell(&app, &principal, "workshop").await?,
            resource,
            categories: nexus_market::resources::CATEGORIES,
            versions,
            csrf: token.csrf(),
        },
    ))
}

pub async fn edit(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Form(form): Form<Create>,
) -> Result<Redirect, AppError> {
    let principal = authorize(&app, &headers, &form.csrf).await?;
    let mut tx = app.pool.begin().await.map_err(|_| AppError::Store)?;
    principal.lock(&mut tx).await?;
    app.resources
        .edit_draft(
            &mut tx,
            principal.account_id(),
            id,
            &form.title,
            &form.description,
            &form.category,
        )
        .await?;
    tx.commit().await.map_err(|_| AppError::Store)?;
    Ok(Redirect::to(&format!("/author/resources/{id}")))
}

pub async fn upload(
    State(app): State<App>,
    headers: HeaderMap,
    Path(resource): Path<Uuid>,
    uri: axum::http::Uri,
    mut data: Multipart,
) -> Result<Redirect, AppError> {
    let (token, principal) = authenticate(&app, &headers).await?;
    let owner = principal.account_id();
    app.resources.draft(owner, resource).await?;
    let permit = app.storage.try_transfer().ok_or(AppError::Busy)?;

    // Время ограничивает всю форму, а не только промежутки между её фрагментами.
    // Поэтому даже клиент, медленно присылающий байты, освобождает слот передачи.
    let (bytes, cover, label, changelog) = tokio::time::timeout(UPLOAD_TIMEOUT, async {
        // CSRF проверяется до чтения файла. Форма всегда отправляет скрытое поле первым.
        let csrf = data
            .next_field()
            .await
            .map_err(multipart_error)?
            .filter(|field| field.name() == Some("csrf"))
            .ok_or(AppError::Csrf)?;
        let mut csrf = csrf;
        let mut submitted = Vec::new();
        while let Some(chunk) = csrf.chunk().await.map_err(multipart_error)? {
            if submitted.len() + chunk.len() > 64 {
                return Err(AppError::Csrf);
            }
            submitted.extend_from_slice(&chunk);
        }
        drop(csrf);
        let submitted = std::str::from_utf8(&submitted).map_err(|_| AppError::Csrf)?;
        check_csrf(&token, submitted)?;

        let mut file = data
            .next_field()
            .await
            .map_err(multipart_error)?
            .filter(|field| field.name() == Some("archive") && field.file_name().is_some())
            .ok_or(AppError::Invalid("Выберите ZIP-архив."))?;
        let mut bytes = Vec::new();
        while let Some(chunk) = file.chunk().await.map_err(multipart_error)? {
            if bytes.len() + chunk.len() > MAX_ARCHIVE {
                return Err(AppError::TooLarge);
            }
            bytes.extend_from_slice(&chunk);
        }
        drop(file);
        let mut cover = Vec::new();
        let mut fields = 0;
        let (mut label, mut changelog) = (None, None);
        while let Some(mut field) = data.next_field().await.map_err(multipart_error)? {
            if matches!(field.name(), Some("label" | "changelog")) {
                let target = if field.name() == Some("label") {
                    &mut label
                } else {
                    &mut changelog
                };
                if target.is_some() {
                    return Err(AppError::Invalid("Повтор поля версии."));
                }
                let mut value = Vec::new();
                while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
                    if value.len() + chunk.len() > 4000 {
                        return Err(AppError::Invalid("Слишком длинное описание версии."));
                    }
                    value.extend_from_slice(&chunk);
                }
                *target = Some(
                    String::from_utf8(value)
                        .map_err(|_| AppError::Invalid("Некорректный текст версии."))?,
                );
                continue;
            }
            if field.name() != Some("cover") || uri.path().ends_with("/mock-versions") {
                return Err(AppError::Invalid("Ожидается обложка ресурса."));
            }
            fields += 1;
            if fields > 4 {
                return Err(AppError::Invalid("До четырёх изображений на версию."));
            }
            let mut image = Vec::new();
            while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
                if image.len() + chunk.len() > super::covers::MAX_INPUT {
                    return Err(AppError::Invalid("Обложка не должна превышать 3 МиБ."));
                }
                image.extend_from_slice(&chunk);
            }
            if !image.is_empty() {
                cover.push(image);
            }
        }
        if bytes.is_empty() {
            return Err(AppError::Invalid(
                "Форма должна содержать один непустой ZIP-архив.",
            ));
        }
        Ok::<_, AppError>((
            bytes,
            cover,
            label.unwrap_or_default(),
            changelog.unwrap_or_default(),
        ))
    })
    .await
    .map_err(|_| AppError::UploadTimeout)??;

    // После полного приёма формы фиксация переживает отключение клиента.
    // Это сохраняет блокировку квот до завершения фоновой записи файла.
    let storage = app.storage.clone();
    storage
        .spawn_protected(permit, async move {
            let cover = tokio::task::spawn_blocking(move || {
                cover
                    .into_iter()
                    .map(super::covers::encode)
                    .collect::<Result<Vec<_>, _>>()
            })
            .await
            .map_err(|_| AppError::Store)??;
            // Сеанс блокируется до фиксации версии и освобождается при отказе.
            let mut transaction = app.pool.begin().await.map_err(|_| AppError::Store)?;
            principal.lock(&mut transaction).await?;
            let limits = app
                .resources
                .reserve_capacity(&mut transaction, owner, bytes.len() as i64)
                .await?;
            if !app
                .storage
                .check_capacity(bytes.len(), limits.max_total_bytes, limits.max_total_files)
                .await
                .map_err(|_| AppError::Archive)?
            {
                return Err(AppError::Quota);
            }
            let archive = app
                .storage
                .save(bytes)
                .await
                .map_err(|_| AppError::Archive)?;
            if let Err(error) = app
                .resources
                .enqueue_version(
                    &mut transaction,
                    owner,
                    resource,
                    &archive,
                    uri.path().ends_with("/mock-versions"),
                )
                .await
            {
                // COMMIT ещё не выполнялся. При неуспешном удалении файл учитывается общей квотой.
                app.storage.remove_unregistered(archive.id).await;
                return Err(error.into());
            }
            if let Err(error) = app
                .resources
                .snapshot(&mut transaction, archive.id, &label, &changelog)
                .await
            {
                app.storage.remove_unregistered(archive.id).await;
                return Err(error.into());
            }
            for (index, jpeg) in cover.into_iter().enumerate() {
                let result = if index == 0 {
                    app.resources
                        .store_cover(&mut transaction, archive.id, jpeg)
                        .await
                } else {
                    app.resources
                        .store_gallery(&mut transaction, archive.id, index as i16 + 1, jpeg)
                        .await
                };
                if let Err(error) = result {
                    app.storage.remove_unregistered(archive.id).await;
                    return Err(error.into());
                }
            }
            // Неопределённый результат COMMIT требует сохранить файл для сверки.
            transaction.commit().await.map_err(|_| {
                eprintln!(
                    "Неизвестен результат COMMIT для ZIP {}. Выполните storage audit.",
                    archive.id
                );
                AppError::CommitUnknown
            })?;
            Ok(Redirect::to(&format!(
                "/author/resources/{resource}#version-{}",
                archive.id
            )))
        })
        .await
        .map_err(|_| AppError::Store)?
}

pub async fn queue(
    State(app): State<App>,
    headers: HeaderMap,
    Query(page): Query<Pagination>,
) -> Result<Response, AppError> {
    let (token, principal) = authenticate(&app, &headers).await?;
    let resources = app
        .resources
        .review_queue(principal.account_id(), page)
        .await?;
    Ok(view::render(
        StatusCode::OK,
        Queue {
            shell: super::member_shell(&app, &principal, "moderation").await?,
            resources,
            csrf: token.csrf(),
        },
    ))
}

pub async fn decide(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Form(form): Form<Decision>,
) -> Result<Redirect, AppError> {
    let principal = authorize(&app, &headers, &form.csrf).await?;
    let decision = match form.decision.as_str() {
        "offer" if app.mock.is_some() => Review::Offer,
        "approve" => Review::Approve,
        "reject" => Review::Reject,
        _ => return Err(AppError::Invalid("Выберите решение модерации.")),
    };
    if matches!(decision, Review::Approve | Review::Offer) {
        let archive = app
            .resources
            .approval_archive(principal.account_id(), id)
            .await?;
        let _permit = app.storage.try_transfer().ok_or(AppError::Busy)?;
        let bytes = app
            .storage
            .read(&archive)
            .await
            .map_err(|_| AppError::Archive)?;
        check_content(&app, &archive, &bytes).await?;
        // Роль и состояние повторно проверяются в транзакции review.
    }
    let mut transaction = app.pool.begin().await.map_err(|_| AppError::Store)?;
    principal.lock(&mut transaction).await?;
    app.resources
        .review(
            &mut transaction,
            principal.account_id(),
            id,
            decision,
            &form.reason,
        )
        .await?;
    transaction.commit().await.map_err(|_| AppError::Store)?;
    Ok(Redirect::to("/admin/moderation"))
}

pub async fn revoke(
    State(app): State<App>,
    headers: HeaderMap,
    Path(version): Path<Uuid>,
    Form(form): Form<Revoke>,
) -> Result<Redirect, AppError> {
    let principal = authorize(&app, &headers, &form.csrf).await?;
    let mut transaction = app.pool.begin().await.map_err(|_| AppError::Store)?;
    principal.lock(&mut transaction).await?;
    let resource = app
        .resources
        .revoke(
            &mut transaction,
            principal.account_id(),
            version,
            &form.reason,
        )
        .await?;
    transaction.commit().await.map_err(|_| AppError::Store)?;
    Ok(Redirect::to(&format!("/author/resources/{resource}")))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct CatalogQuery {
    after: Option<nexus_foundation::Cursor>,
    q: String,
    sort: String,
    category: String,
}

pub async fn catalog(
    State(app): State<App>,
    headers: HeaderMap,
    Query(filter): Query<CatalogQuery>,
) -> Result<Response, AppError> {
    let query = filter.q.trim().to_owned();
    if query.chars().count() > 100 || !matches!(filter.sort.as_str(), "" | "new" | "old") {
        return Err(AppError::Invalid("Проверьте параметры поиска."));
    }
    if !filter.category.is_empty() && !nexus_market::resources::valid_category(&filter.category) {
        return Err(AppError::Invalid("Неизвестная категория."));
    }
    let oldest = filter.sort == "old";
    Ok(view::render(
        StatusCode::OK,
        Catalog {
            categories: nexus_market::resources::CATEGORIES,
            category: filter.category.clone(),
            mock: app.mock.is_some(),
            shell: super::shell(&app, &headers, "market").await?,
            resources: app
                .resources
                .catalog(
                    Pagination::from_cursor(filter.after),
                    &query,
                    oldest,
                    &filter.category,
                    "",
                )
                .await?,
            encoded: percent_encoding::utf8_percent_encode(
                &query,
                percent_encoding::NON_ALPHANUMERIC,
            )
            .to_string(),
            query,
            oldest,
        },
    ))
}

pub async fn published(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Response, AppError> {
    let resource = app.resources.published(id).await?;
    Ok(view::render(
        StatusCode::OK,
        Published {
            slots: app.resources.gallery_slots(resource.version).await?,
            history: app.resources.history(id).await?,
            shell: super::shell(&app, &headers, "market").await?,
            resource,
        },
    ))
}

pub async fn latest(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    method: Method,
) -> Result<Response, AppError> {
    let version = app.resources.published_version(id).await?;
    public_download(&app, version, method == Method::GET).await
}

pub async fn by_version(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    method: Method,
) -> Result<Response, AppError> {
    match public_download(&app, id, method == Method::GET).await {
        Err(AppError::NotFound) if app.mock.is_some() => (),
        result => return result,
    }
    let (_, user) = authenticate(&app, &headers)
        .await
        .map_err(|_| AppError::NotFound)?;
    use nexus_market::commerce::entitlements;
    let archive = entitlements::download(&app.pool, user.account_id(), id).await?;
    let permit = app.storage.try_transfer().ok_or(AppError::Busy)?;
    let bytes = app
        .storage
        .read(&archive)
        .await
        .map_err(|_| AppError::Archive)?;
    check_content(&app, &archive, &bytes).await?;
    let (_, current) = authenticate(&app, &headers).await?;
    entitlements::download(&app.pool, current.account_id(), id).await?;
    if method == Method::GET {
        app.resources.count_download(id).await?;
    }
    Ok(attachment(bytes, permit))
}

async fn public_download(app: &App, version: Uuid, count: bool) -> Result<Response, AppError> {
    let archive = app.resources.download(version).await?;
    let permit = app.storage.try_transfer().ok_or(AppError::Busy)?;
    let bytes = app
        .storage
        .read(&archive)
        .await
        .map_err(|_| AppError::Archive)?;
    check_content(app, &archive, &bytes).await?;
    // Пока файл читался, версия могла быть отозвана или заменена.
    app.resources.download(version).await?;
    if count {
        app.resources.count_download(version).await?;
    }
    Ok(attachment(bytes, permit))
}

pub async fn moderator_archive(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Response, AppError> {
    let (_, principal) = authenticate(&app, &headers).await?;
    let actor = principal.account_id();
    let archive = app.resources.review_archive(actor, id).await?;
    let permit = app.storage.try_transfer().ok_or(AppError::Busy)?;
    let bytes = app
        .storage
        .read(&archive)
        .await
        .map_err(|_| AppError::Archive)?;
    check_content(&app, &archive, &bytes).await?;
    app.resources.review_archive(actor, id).await?;
    Ok(attachment(bytes, permit))
}

async fn check_content(
    app: &App,
    archive: &nexus_market::resources::Archive,
    bytes: &[u8],
) -> Result<(), AppError> {
    crate::antivirus::scan(&app.resources, archive, bytes, "access")
        .await
        .map_err(|_| AppError::Archive)
}

struct Transfer {
    bytes: Vec<u8>,
    _permit: OwnedSemaphorePermit,
}

impl AsRef<[u8]> for Transfer {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

fn attachment(bytes: Vec<u8>, permit: OwnedSemaphorePermit) -> Response {
    (
        [
            (header::CONTENT_TYPE, "application/zip"),
            (
                header::HeaderName::from_static("x-nexus-antivirus"),
                crate::antivirus::status(),
            ),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"mta-resource.zip\"",
            ),
        ],
        Bytes::from_owner(Transfer {
            bytes,
            _permit: permit,
        }),
    )
        .into_response()
}

fn multipart_error(error: MultipartError) -> AppError {
    if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
        AppError::TooLarge
    } else {
        AppError::Invalid("Не удалось прочитать форму загрузки.")
    }
}
