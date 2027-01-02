use super::{HttpState, SettingsOperation, authorized};
use crate::{PromptKind, cancelled};
use axum::{
    Json,
    body::to_bytes,
    extract::{Path, Query, Request, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use echo_screen_contract::{
    settings_v1::{PromptSaveV1, SettingsPatchV1},
    settings_v2::{MuseProbeRequestV2, OpenAiApiKeyRequestV2, PortosOperationV2, SettingsPatchV2},
};
use std::time::Duration;

async fn guard(state: &HttpState, uri: &Uri, headers: &HeaderMap) -> Result<(), StatusCode> {
    let core = state.core.lock().await;
    if !authorized(&core, uri) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if headers
        .get("origin")
        .is_some_and(|origin| origin != state.origin.as_str())
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if *state.stop.borrow() || state.drain.borrow().is_some() || !core.accepting() || state.settings.is_none() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    Ok(())
}

pub(super) async fn snapshot(State(state): State<HttpState>, request: Request) -> Response {
    read(state, request, SettingsOperation::Snapshot).await
}

pub(super) async fn snapshot_v2(State(state): State<HttpState>, request: Request) -> Response {
    let include_muse = Query::<Vec<(String, String)>>::try_from_uri(request.uri()).is_ok_and(|Query(pairs)| {
        let mut values = pairs.iter().filter(|(key, _)| key == "include_muse");
        values.next().is_some_and(|(_, value)| value == "true") && values.next().is_none()
    });
    read(state, request, SettingsOperation::SnapshotV2 { include_muse }).await
}

async fn read(state: HttpState, request: Request, operation: SettingsOperation) -> Response {
    if let Err(status) = guard(&state, request.uri(), request.headers()).await {
        return status.into_response();
    }
    state.settings_dispatch().send(request.uri().clone(), operation).await
}

fn json_media(request: &Request) -> bool {
    request
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
        })
}

pub(super) async fn save(State(state): State<HttpState>, request: Request) -> Response {
    submit(state, request, 65_536, decode_v1).await
}

/// Software installation requires a live, paired Settings host and the
/// screen's own Origin, including when a client holds back part of the body.
pub(super) async fn updates(
    State(state): State<HttpState>,
    request: Request,
) -> Result<Json<crate::screen_updates::Status>, StatusCode> {
    guard(&state, request.uri(), request.headers()).await?;
    if request.headers().get_all("origin").iter().count() != 1 {
        return Err(StatusCode::FORBIDDEN);
    }
    if !json_media(&request) || request.headers().get_all("content-type").iter().count() != 1 {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let (parts, body) = request.into_parts();
    let Query(pairs) = Query::<Vec<(String, String)>>::try_from_uri(&parts.uri).map_err(|_| StatusCode::BAD_REQUEST)?;
    if pairs.len() != 1 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let bytes = tokio::select! {
        biased;
        () = cancelled(state.stop.clone()) => return Err(StatusCode::SERVICE_UNAVAILABLE),
        () = crate::draining(state.drain.clone()) => return Err(StatusCode::SERVICE_UNAVAILABLE),
        result = tokio::time::timeout(Duration::from_secs(2), to_bytes(body, 256)) => result
            .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
            .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?,
    };
    let command = crate::screen_updates::decode(&bytes).ok_or(StatusCode::BAD_REQUEST)?;
    guard(&state, &parts.uri, &parts.headers).await?;
    if state.settings.as_ref().is_none_or(tokio::sync::mpsc::Sender::is_closed) {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    tokio::time::timeout(Duration::from_secs(8), crate::ota::exchange(command))
        .await
        .map(Json)
        .map_err(|_| StatusCode::GATEWAY_TIMEOUT)
}

pub(super) async fn save_v2(State(state): State<HttpState>, request: Request) -> Response {
    submit(state, request, 65_536, decode_v2).await
}

pub(super) async fn portos_v2(State(state): State<HttpState>, request: Request) -> Response {
    submit(state, request, 65_536, |bytes| {
        serde_json::from_slice::<PortosOperationV2>(bytes)
            .ok()
            .map(SettingsOperation::PortosV2)
    })
    .await
}

pub(super) async fn openai_v2(State(state): State<HttpState>, request: Request) -> Response {
    read(state, request, SettingsOperation::OpenAiSnapshot).await
}

pub(super) async fn muse_v2(State(state): State<HttpState>, request: Request) -> Response {
    submit(state, request, 1024, |bytes| {
        serde_json::from_slice::<MuseProbeRequestV2>(bytes)
            .ok()
            .map(|_| SettingsOperation::MuseProbe)
    })
    .await
}

pub(super) async fn openai_operation_v2(State(state): State<HttpState>, request: Request) -> Response {
    submit(state, request, 1024, |bytes| {
        serde_json::from_slice(bytes)
            .ok()
            .map(SettingsOperation::OpenAiOperation)
    })
    .await
}

/// The key is decoded once into its private input type; no echo, no logging.
pub(super) async fn openai_api_key_v2(State(state): State<HttpState>, request: Request) -> Response {
    submit(state, request, 32_768, |bytes| {
        serde_json::from_slice::<OpenAiApiKeyRequestV2>(bytes)
            .ok()
            .map(SettingsOperation::OpenAiApiKey)
    })
    .await
}

pub(super) async fn prompt(State(state): State<HttpState>, Path(kind): Path<String>, request: Request) -> Response {
    if let Err(status) = guard(&state, request.uri(), request.headers()).await {
        return status.into_response();
    }
    let kind = match kind.as_str() {
        "voice" => PromptKind::Voice,
        "runner" => PromptKind::Runner,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    submit(state, request, 196_672, |bytes| {
        serde_json::from_slice::<PromptSaveV1>(bytes)
            .ok()
            .map(|body| SettingsOperation::Prompt(kind, body))
    })
    .await
}

async fn submit(
    state: HttpState,
    request: Request,
    limit: usize,
    decode: impl FnOnce(&[u8]) -> Option<SettingsOperation>,
) -> Response {
    if let Err(status) = guard(&state, request.uri(), request.headers()).await {
        return status.into_response();
    }
    if !json_media(&request) {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    let uri = request.uri().clone();
    let bytes = tokio::select! {
        biased;
        () = cancelled(state.stop.clone()) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        () = crate::draining(state.drain.clone()) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        bytes = to_bytes(request.into_body(), limit) => bytes,
    };
    let Ok(bytes) = bytes else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let Some(operation) = decode(&bytes) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    state.settings_dispatch().send(uri, operation).await
}

fn decode_v1(bytes: &[u8]) -> Option<SettingsOperation> {
    let body: SettingsPatchV1 = serde_json::from_slice(bytes).ok()?;
    body.settings.is_nonempty().then_some(SettingsOperation::Save(body))
}

fn decode_v2(bytes: &[u8]) -> Option<SettingsOperation> {
    let body: SettingsPatchV2 = serde_json::from_slice(bytes).ok()?;
    body.settings.valid_shape().then_some(SettingsOperation::SaveV2(body))
}
