use super::{guard, validate};
use crate::{
    packs::{jobs, view},
    screen_http::HttpState,
};
use axum::{
    Json,
    extract::{Path, Request, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    version: u8,
    revision: u64,
    id: String,
}

pub(crate) async fn install(State(state): State<HttpState>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let result = async {
        let uri = parts.uri.clone();
        let gallery = guard(&state, &uri, &parts.headers).await?;
        let input: Input = view::input(&state, Request::from_parts(parts, body)).await?;
        if input.version != 1 {
            return Err(StatusCode::BAD_REQUEST);
        }
        validate(input.revision, &input.id)?;
        // Keep the revision current until admission has committed.
        let snapshot = gallery.snapshot.lock().await;
        let release = snapshot
            .as_ref()
            .filter(|snapshot| snapshot.revision == input.revision)
            .ok_or(StatusCode::CONFLICT)?;
        let (url, digest) = release
            .release
            .archive(&input.id)
            .ok_or(StatusCode::UNPROCESSABLE_ENTITY)?;
        let writer = state.settings.as_ref().ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
        if writer.is_closed() {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        jobs::admit(&state, &uri, jobs::Source::Gallery { id: input.id, url }, digest).await
    }
    .await;
    result.unwrap_or_else(IntoResponse::into_response)
}

pub(crate) async fn receipt(
    State(state): State<HttpState>,
    Path(job): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let result = async {
        guard(&state, &uri, &headers).await?;
        if job.is_empty() || !job.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(StatusCode::BAD_REQUEST);
        }
        let jobs = state.packs.jobs.lock().await;
        jobs.receipt(&job).map(Json).ok_or(StatusCode::NOT_FOUND)
    }
    .await;
    result.into_response()
}
