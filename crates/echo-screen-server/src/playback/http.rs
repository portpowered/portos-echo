use super::{Binding, Report, relay};
use crate::{
    screen_core::Core,
    screen_http::{HttpState, authorized},
};
use axum::{
    Router,
    body::to_bytes,
    extract::{Path, Query, Request, State},
    http::{StatusCode, Uri, header},
    response::Response,
    routing::{get, post},
};
use std::time::Duration;

pub(crate) fn routes() -> Router<HttpState> {
    Router::new()
        .route("/_screen/playback", post(report))
        .route("/_screen/playback/{session}/{file}", get(media))
}

pub(crate) fn bind(core: &Core, request: &Request, origin: &str) -> Option<Binding> {
    if request
        .headers()
        .get_all(header::ORIGIN)
        .iter()
        .any(|sent| sent != origin)
    {
        return None;
    }
    let Query(pairs) = Query::<Vec<(String, String)>>::try_from_uri(request.uri()).ok()?;
    let mut flags = pairs.iter().filter(|(key, _)| key == "playback");
    if flags.next()?.1 != "1" || flags.next().is_some() || !core.accepting() {
        return None;
    }
    core.player.bind(core.clients.last()?.frames.downgrade())
}

fn guard(core: &Core, state: &HttpState, uri: &Uri) -> Result<(), StatusCode> {
    if !authorized(core, uri) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if !core.accepting() || *state.stop.borrow() || state.drain.borrow().is_some() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    Ok(())
}

async fn report(State(state): State<HttpState>, request: Request) -> Result<StatusCode, StatusCode> {
    let (parts, body) = request.into_parts();
    guard(&*state.core.lock().await, &state, &parts.uri)?;
    let mut origins = parts.headers.get_all(header::ORIGIN).iter();
    if origins.next().is_none_or(|origin| origin != state.origin.as_str()) || origins.next().is_some() {
        return Err(StatusCode::FORBIDDEN);
    }
    let mut media = parts.headers.get_all(header::CONTENT_TYPE).iter();
    if media.next().is_none_or(|kind| kind != "application/json") || media.next().is_some() {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let bytes = tokio::time::timeout(Duration::from_secs(2), to_bytes(body, 512))
        .await
        .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    let body = serde_json::from_slice::<Report>(&bytes).map_err(|_| StatusCode::BAD_REQUEST)?;
    let core = state.core.lock().await;
    guard(&core, &state, &parts.uri)?;
    if core.player.report(&body) {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(StatusCode::CONFLICT)
    }
}

async fn media(
    State(state): State<HttpState>,
    Path((session, file)): Path<(String, String)>,
    request: Request,
) -> Result<Response, StatusCode> {
    let source = {
        let core = state.core.lock().await;
        guard(&core, &state, request.uri())?;
        let inner = core.player.lock();
        inner
            .track
            .as_ref()
            .filter(|track| track.source.id == session)
            .map(|track| track.source.clone())
            .ok_or(StatusCode::NOT_FOUND)?
    };
    if request
        .headers()
        .get_all(header::ORIGIN)
        .iter()
        .any(|origin| origin != state.origin.as_str())
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let query = request.uri().query().ok_or(StatusCode::UNAUTHORIZED)?;
    if !query.strip_prefix("token=").is_some_and(|value| {
        value.len() <= 512
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~%+*".contains(&b))
    }) {
        return Err(StatusCode::BAD_REQUEST);
    }
    if request.headers().get_all(header::RANGE).iter().count() > 1 {
        return Err(StatusCode::RANGE_NOT_SATISFIABLE);
    }
    let range = request
        .headers()
        .get(header::RANGE)
        .map(|value| value.to_str().map_err(|_| StatusCode::BAD_REQUEST))
        .transpose()?;
    relay::serve(source, &file, query, range).await
}
