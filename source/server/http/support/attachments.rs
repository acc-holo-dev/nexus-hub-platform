use axum::{
    Form,
    extract::{FromRequest, Multipart, Request, multipart::MultipartError},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use image::ImageFormat;
use nexus_people::{
    identity::Token,
    support::attachments::{Download, FILES_PER_REPLY, MAX_FILE, Upload},
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;

use crate::{http::check_csrf, view::AppError};

pub(super) const MAX_REQUEST: usize = FILES_PER_REPLY * MAX_FILE + 64 * 1024;
static IMAGE_WORKERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

const INVALID_FORM: &str = "Некорректная форма ответа.";
const INVALID_FILE: &str = "Выберите PNG, JPEG, TXT или LOG. Текст должен быть в UTF-8.";

pub(super) struct Reply {
    pub body: String,
    pub files: Vec<RawFile>,
}

pub(super) struct RawFile {
    name: String,
    bytes: Vec<u8>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TextReply {
    csrf: String,
    body: String,
}

pub(super) async fn read(request: Request, token: &Token) -> Result<Reply, AppError> {
    let multipart = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("multipart/form-data"))
        });
    if !multipart {
        let Form(form) = Form::<TextReply>::from_request(request, &())
            .await
            .map_err(|_| AppError::Invalid(INVALID_FORM))?;
        check_csrf(token, &form.csrf)?;
        return Ok(Reply {
            body: form.body,
            files: Vec::new(),
        });
    }

    let mut form = Multipart::from_request(request, &())
        .await
        .map_err(|_| AppError::Invalid(INVALID_FORM))?;
    let mut body = None;
    let mut verified = false;
    let mut files = Vec::new();
    while let Some(mut field) = form.next_field().await.map_err(multipart_error)? {
        match field.name() {
            Some("csrf") if !verified && field.file_name().is_none() => {
                let proof = field.text().await.map_err(multipart_error)?;
                check_csrf(token, &proof)?;
                verified = true;
            }
            Some("body") if verified && body.is_none() && field.file_name().is_none() => {
                body = Some(field.text().await.map_err(multipart_error)?);
            }
            Some("files") if verified => {
                let name = field
                    .file_name()
                    .ok_or(AppError::Invalid(INVALID_FORM))?
                    .to_owned();
                let mut bytes = Vec::new();
                while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
                    if bytes.len() + chunk.len() > MAX_FILE {
                        return Err(AppError::AttachmentSize);
                    }
                    bytes.extend_from_slice(&chunk);
                }
                if name.is_empty() && bytes.is_empty() {
                    continue;
                }
                if bytes.is_empty() {
                    return Err(AppError::Invalid("Вложение пустое."));
                }
                if files.len() == FILES_PER_REPLY {
                    return Err(AppError::AttachmentQuota);
                }
                files.push(RawFile { name, bytes });
            }
            _ if !verified => return Err(AppError::Csrf),
            _ => return Err(AppError::Invalid(INVALID_FORM)),
        }
    }
    if !verified {
        return Err(AppError::Csrf);
    }
    Ok(Reply {
        body: body.ok_or(AppError::Invalid(INVALID_FORM))?,
        files,
    })
}

fn multipart_error(error: MultipartError) -> AppError {
    if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
        AppError::AttachmentSize
    } else {
        AppError::Invalid(INVALID_FORM)
    }
}

pub(super) async fn normalize(raw: Vec<RawFile>) -> Result<Vec<Upload>, AppError> {
    let mut files = Vec::with_capacity(raw.len());
    for file in raw {
        let (stem, extension) = file
            .name
            .rsplit_once('.')
            .ok_or(AppError::Invalid(INVALID_FILE))?;
        if stem.trim().is_empty()
            || stem.starts_with('.')
            || file.name.chars().count() > 120
            || !stem
                .chars()
                .all(|c| c.is_alphanumeric() || " ._-()".contains(c))
        {
            return Err(AppError::Invalid(
                "Имя вложения содержит недопустимые символы.",
            ));
        }
        let (kind, content) = match extension.to_ascii_lowercase().as_str() {
            "txt" | "log" => {
                let text = std::str::from_utf8(&file.bytes)
                    .map_err(|_| AppError::Invalid(INVALID_FILE))?;
                if text
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
                {
                    return Err(AppError::Invalid(INVALID_FILE));
                }
                (
                    if extension.eq_ignore_ascii_case("log") {
                        "log"
                    } else {
                        "txt"
                    },
                    file.bytes,
                )
            }
            ext @ ("jpg" | "jpeg" | "png") => {
                let format = if ext == "png" {
                    ImageFormat::Png
                } else {
                    ImageFormat::Jpeg
                };
                if image::guess_format(&file.bytes).ok() != Some(format) {
                    return Err(AppError::Invalid(INVALID_FILE));
                }
                let permit = IMAGE_WORKERS.try_acquire().map_err(|_| AppError::Busy)?;
                let encoded = tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    crate::http::covers::encode(file.bytes)
                })
                .await
                .map_err(|_| AppError::Store)??;
                ("jpg", encoded)
            }
            _ => return Err(AppError::Invalid(INVALID_FILE)),
        };
        files.push(Upload {
            name: format!("{stem}.{kind}"),
            kind,
            content,
        });
    }
    Ok(files)
}

pub(super) fn response(file: Download) -> Response {
    let encoded = utf8_percent_encode(&file.file_name, NON_ALPHANUMERIC);
    // Даже текст и изображения выдаются скачиванием из приватного маршрута.
    let disposition = format!(
        "attachment; filename=\"support.{}\"; filename*=UTF-8''{encoded}",
        file.kind
    );
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CONTENT_DISPOSITION, &disposition),
        ],
        file.content,
    )
        .into_response()
}
