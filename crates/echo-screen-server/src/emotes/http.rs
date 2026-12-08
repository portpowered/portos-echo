//! `GET /emotes/v1` and `GET /emotes/v1/{name}`: the current definitions, for
//! a page that plays them on a VRM character. Both need the paired URL.
use super::{EmoteLibrary, builtin, builtin_summaries, format::valid_name};
use crate::screen_http::{HttpState, authorized};
use axum::{
    Json,
    extract::{Path, Request, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

async fn admitted(state: &HttpState, uri: &Uri) -> Result<Option<EmoteLibrary>, StatusCode> {
    let core = state.core.lock().await;
    if !authorized(&core, uri) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if !core.accepting() || *state.stop.borrow() || state.drain.borrow().is_some() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    Ok(state.emotes.library.get().cloned())
}

/// The current emotes: `{"emotes":[{name, description, version, builtin}]}`.
pub(crate) async fn list(State(state): State<HttpState>, request: Request) -> Response {
    let library = match admitted(&state, request.uri()).await {
        Ok(library) => library,
        Err(status) => return status.into_response(),
    };
    let summaries = library.map_or_else(builtin_summaries, |library| library.list());
    let emotes: Vec<Value> = summaries
        .iter()
        .map(|emote| {
            json!({"name": emote.name, "description": emote.description,
                "version": emote.version, "builtin": emote.builtin})
        })
        .collect();
    Json(json!({ "emotes": emotes })).into_response()
}

/// The current definition of one emote plus its `version`; 404 when unknown.
pub(crate) async fn get(State(state): State<HttpState>, Path(name): Path<String>, request: Request) -> Response {
    let library = match admitted(&state, request.uri()).await {
        Ok(library) => library,
        Err(status) => return status.into_response(),
    };
    if !valid_name(&name) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let current = match library {
        Some(library) => library.current(&name),
        None => builtin::named(&name).map(|emote| (emote.clone(), 0)),
    };
    let Some((emote, version)) = current else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut body = emote.to_json();
    body["version"] = version.into();
    Json(body).into_response()
}
