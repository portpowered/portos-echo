//! `/camera-stream/...`: pairing-token admitted like the page's other routes,
//! and 404 throughout when the server has no [`CameraStreams`].
use super::{CameraStreams, StreamError};
use crate::{
    cancelled,
    screen_http::{HttpState, authorized, json_body},
};
use axum::{
    Json,
    body::to_bytes,
    extract::{Path, Query, Request, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use std::{sync::Arc, time::Duration};

pub(crate) const CONFIG_PATH: &str = "/camera-stream/config";
pub(crate) const SESSION_PATH: &str = "/camera-stream/session";
pub(crate) const END_PATH: &str = "/camera-stream/session/{session}/end";
pub(crate) const FRAME_PATH: &str = "/camera-stream/session/{session}/frame";

/// How long Port OS may take to answer the page's offer.
pub(crate) const OPEN_TIMEOUT: Duration = Duration::from_secs(40);
/// The largest frame the page may post.
pub(crate) const MAX_FRAME_BYTES: usize = 512 * 1024;
/// Longer session ids are never issued, so they name no session.
const MAX_SESSION_CHARS: usize = 128;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenBody {
    surface: String,
    component: String,
    sdp: String,
}

pub(crate) async fn config(State(state): State<HttpState>, request: Request) -> Response {
    let streams = match admitted(&state, request.uri(), request.headers()).await {
        Ok(streams) => streams,
        Err(status) => return status.into_response(),
    };
    let Ok(Query(pairs)) = Query::<Vec<(String, String)>>::try_from_uri(request.uri()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let (Some(surface), Some(component)) = (single(&pairs, "surface"), single(&pairs, "component")) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match streams.config(surface, component).await {
        Ok(config) => Json(config).into_response(),
        Err(error) => refusal(error),
    }
}

pub(crate) async fn session(State(state): State<HttpState>, request: Request) -> Response {
    let Some(streams) = state.camera_streams.clone() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let bytes = match json_body(&state, request).await {
        Ok((_, bytes)) => bytes,
        Err(status) => return status.into_response(),
    };
    let Ok(body) = serde_json::from_slice::<OpenBody>(&bytes) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let opened = tokio::select! {
        biased;
        () = cancelled(state.stop.clone()) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        opened = tokio::time::timeout(OPEN_TIMEOUT, streams.open(&body.surface, &body.component, body.sdp)) => opened,
    };
    match opened {
        Ok(Ok(answer)) => Json(answer).into_response(),
        Ok(Err(error)) => refusal(error),
        Err(_) => StatusCode::GATEWAY_TIMEOUT.into_response(),
    }
}

pub(crate) async fn end(State(state): State<HttpState>, Path(session): Path<String>, request: Request) -> Response {
    let streams = match admitted(&state, request.uri(), request.headers()).await {
        Ok(streams) => streams,
        Err(status) => return status.into_response(),
    };
    if named(&session) {
        streams.end(&session).await;
    }
    StatusCode::NO_CONTENT.into_response()
}

pub(crate) async fn frame(State(state): State<HttpState>, Path(session): Path<String>, request: Request) -> Response {
    let streams = match admitted(&state, request.uri(), request.headers()).await {
        Ok(streams) => streams,
        Err(status) => return status.into_response(),
    };
    if !is_jpeg(&request) {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    if !named(&session) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let jpeg = tokio::select! {
        biased;
        () = cancelled(state.stop.clone()) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        jpeg = to_bytes(request.into_body(), MAX_FRAME_BYTES) => jpeg,
    };
    let Ok(jpeg) = jpeg else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    match streams.frame(&session, jpeg) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => refusal(error),
    }
}

/// The streams, for a paired same-origin request while the server runs.
async fn admitted(state: &HttpState, uri: &Uri, headers: &HeaderMap) -> Result<Arc<dyn CameraStreams>, StatusCode> {
    let Some(streams) = state.camera_streams.clone() else {
        return Err(StatusCode::NOT_FOUND);
    };
    if !authorized(&*state.core.lock().await, uri) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if headers
        .get(header::ORIGIN)
        .is_some_and(|origin| origin != state.origin.as_str())
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if *state.stop.borrow() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    Ok(streams)
}

fn refusal(error: StreamError) -> Response {
    match error {
        StreamError::NotShown => StatusCode::NOT_FOUND.into_response(),
        StreamError::Refused(error) => {
            (StatusCode::BAD_GATEWAY, Json(serde_json::json!({ "error": error }))).into_response()
        }
        StreamError::Timeout => StatusCode::GATEWAY_TIMEOUT.into_response(),
        StreamError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE.into_response(),
    }
}

/// The one value of `name` in the query, when there is exactly one.
fn single<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let mut values = pairs.iter().filter(|(key, _)| key == name);
    let (_, value) = values.next()?;
    values.next().is_none().then_some(value.as_str())
}

fn named(session: &str) -> bool {
    !session.is_empty() && session.chars().count() <= MAX_SESSION_CHARS
}

fn is_jpeg(request: &Request) -> bool {
    request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("image/jpeg"))
}
