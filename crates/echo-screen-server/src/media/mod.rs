//! Read-only media on the paired screen listener.
use crate::screen_http::{HttpState, authorized};
use axum::{
    extract::{OriginalUri, State},
    http::{StatusCode, header::CONTENT_TYPE},
    response::{IntoResponse, Response},
};
use std::sync::Arc;

/// Read a regular file from the runtime's managed media roots.
pub trait MediaReader: Send + Sync {
    fn read(&self, path: &str) -> Option<Vec<u8>>;
}

/// Observe a fresh, permissible JPEG without starting a capture or stream.
pub trait LatestFrame: Send + Sync {
    fn latest(&self) -> Option<Vec<u8>>;
}

pub struct Providers {
    pub files: Option<Arc<dyn MediaReader>>,
    pub camera: Option<Arc<dyn LatestFrame>>,
    /// The camera self-check (`crate::camera::check`), on a bridge with a camera.
    pub camera_check: Option<Arc<dyn crate::CameraCheck>>,
}

pub(crate) async fn file(State(state): State<HttpState>, OriginalUri(uri): OriginalUri) -> Response {
    if !authorized(&*state.core.lock().await, &uri) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let path = uri.path();
    if !echo_screen_contract::a2ui::validate::local_media(path) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mime = match path
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let Some(files) = state.media.get().and_then(|providers| providers.files.clone()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let path = path.to_owned();
    let bytes = tokio::task::spawn_blocking(move || files.read(&path))
        .await
        .ok()
        .flatten();
    if !authorized(&*state.core.lock().await, &uri) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    image(mime, bytes)
}

pub(crate) async fn latest(State(state): State<HttpState>, OriginalUri(uri): OriginalUri) -> Response {
    let core = state.core.lock().await;
    if !authorized(&core, &uri) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let bytes = state
        .media
        .get()
        .and_then(|providers| providers.camera.as_ref()?.latest());
    image("image/jpeg", bytes)
}

fn image(mime: &'static str, bytes: Option<Vec<u8>>) -> Response {
    bytes.map_or_else(
        || StatusCode::NOT_FOUND.into_response(),
        |bytes| ([(CONTENT_TYPE, mime)], bytes).into_response(),
    )
}

#[cfg(test)]
mod tests;
