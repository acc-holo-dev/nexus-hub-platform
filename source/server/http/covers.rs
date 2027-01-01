use crate::{app::App, view::AppError};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
use image::{ImageDecoder, ImageFormat, ImageReader, Limits, codecs::jpeg::JpegEncoder};
use std::io::Cursor;
use uuid::Uuid;

pub const MAX_INPUT: usize = 3 * 1024 * 1024;

pub fn encode(input: Vec<u8>) -> Result<Vec<u8>, AppError> {
    let invalid = || AppError::Invalid("Выберите JPEG или PNG до 3 МиБ, не более 4096 × 4096.");
    let mut reader = ImageReader::new(Cursor::new(input))
        .with_guessed_format()
        .map_err(|_| invalid())?;
    if !matches!(reader.format(), Some(ImageFormat::Jpeg | ImageFormat::Png)) {
        return Err(invalid());
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|_| invalid())?;
    let orientation = decoder.orientation().map_err(|_| invalid())?;
    let mut frame = image::DynamicImage::from_decoder(decoder).map_err(|_| invalid())?;
    frame.apply_orientation(orientation);
    let rgb = frame.thumbnail(1120, 840).to_rgb8();
    let mut output = Vec::new();
    JpegEncoder::new_with_quality(&mut output, 86)
        .encode_image(&rgb)
        .map_err(|_| invalid())?;
    if output.len() > 1024 * 1024 {
        return Err(invalid());
    }
    Ok(output)
}

pub async fn show(
    State(app): State<App>,
    Path(version): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let actor = match super::authenticate(&app, &headers).await {
        Ok((_, user)) => Some(user.account_id()),
        Err(AppError::SignIn) => None,
        Err(error) => return Err(error),
    };
    let bytes = app.resources.cover(version, actor).await?;
    Ok(([(header::CONTENT_TYPE, "image/jpeg")], bytes).into_response())
}

pub async fn gallery(
    State(app): State<App>,
    Path((version, slot)): Path<(Uuid, i16)>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let actor = match super::authenticate(&app, &headers).await {
        Ok((_, user)) => Some(user.account_id()),
        Err(AppError::SignIn) => None,
        Err(error) => return Err(error),
    };
    let bytes = app.resources.gallery_image(version, slot, actor).await?;
    Ok(([(header::CONTENT_TYPE, "image/jpeg")], bytes).into_response())
}
