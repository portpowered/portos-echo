use crate::{
    camera_stream::http as camera_stream,
    cancelled, screen_assets,
    screen_core::Core,
    screen_settings::{SettingsDispatch, SettingsOperation, SettingsRequest},
};
#[path = "screen_settings_http.rs"]
mod settings_http;
pub(crate) mod stage;
use axum::{
    Extension, Router,
    body::to_bytes,
    extract::{Query, Request, State},
    http::{StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response, Sse},
    routing::{get, post},
};
use echo_screen_contract::{UiAction, a2ui::ClientMessage};
use futures_util::stream;
use std::{convert::Infallible, sync::Arc};
use tokio::sync::{Mutex, mpsc, watch};

#[derive(Clone)]
pub(super) struct HttpState {
    pub(crate) core: Arc<Mutex<Core>>,
    pub(crate) actions: mpsc::Sender<UiAction>,
    pub(crate) a2ui: mpsc::Sender<ClientMessage>,
    pub(crate) stage: mpsc::Sender<stage::StageReport>,
    pub(crate) stop: watch::Receiver<bool>,
    pub(crate) drain: watch::Receiver<Option<tokio::time::Instant>>,
    pub(crate) packs: Arc<crate::packs::Files>,
    pub(crate) origin: String,
    pub(crate) build: Arc<str>,
    pub(crate) settings: Option<mpsc::Sender<SettingsRequest>>,
    pub(crate) camera: Option<crate::Camera>,
    pub(crate) camera_streams: Option<Arc<dyn crate::CameraStreams>>,
    pub(crate) wifi: Option<crate::WifiRelay>,
    pub(crate) emotes: crate::emotes::Shelf,
}

pub(crate) fn router(state: HttpState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/tokens.css", get(screen_assets::tokens))
        .route("/screen.css", get(screen_assets::css))
        .route("/fonts/manrope-latin-wght-normal.woff2", get(screen_assets::font))
        .route("/screen.js", get(screen_assets::js))
        .route("/vrm.js", get(screen_assets::vrm))
        .route("/events", get(events))
        .route("/actions", post(actions_post))
        .route(echo_screen_contract::a2ui::ACTIONS_PATH, post(a2ui_post))
        .route(
            crate::screen_stream::a2ui::SETTINGS_PATH,
            get(crate::screen_stream::a2ui::settings),
        )
        .route("/_screen/wifi", post(crate::screen_wifi::post))
        .route(stage::PATH, post(stage::post))
        .route("/camera/v1/events", get(crate::camera::http::events))
        .route("/camera/v1/results/{id}", post(crate::camera::http::result))
        .route("/camera/v1/frames/{id}", post(crate::camera::stream::frame))
        .route(camera_stream::CONFIG_PATH, get(camera_stream::config))
        .route(camera_stream::SESSION_PATH, post(camera_stream::session))
        .route(camera_stream::END_PATH, post(camera_stream::end))
        .route(camera_stream::FRAME_PATH, post(camera_stream::frame))
        .route("/settings/v1", get(settings_http::snapshot).post(settings_http::save))
        .route("/settings/v1/prompts/{kind}", post(settings_http::prompt))
        .route(
            "/settings/v2",
            get(settings_http::snapshot_v2).patch(settings_http::save_v2),
        )
        .route("/settings/v2/portos", post(settings_http::portos_v2))
        .route("/settings/v2/muse", post(settings_http::muse_v2))
        .route(
            "/settings/v2/openai",
            get(settings_http::openai_v2).post(settings_http::openai_operation_v2),
        )
        .route("/settings/v2/openai/api-key", post(settings_http::openai_api_key_v2))
        .route("/emotes/v1", get(crate::emotes::http::list))
        .route("/emotes/v1/{name}", get(crate::emotes::http::get))
        .route("/screen-packs/v1", get(crate::packs::view::snapshot))
        .route("/screen-packs/v1/install", post(crate::packs::jobs::install))
        .route("/screen-packs/v1/selection", post(crate::packs::view::selection))
        .route("/screen-packs/v1/{pack}/{*file}", get(crate::packs::http::file))
        .route("/_screen/pack-gallery/v1", get(crate::packs::gallery::catalog))
        .route("/_screen/pack-gallery/v1/install", post(crate::packs::gallery::install))
        .route(
            "/_screen/pack-gallery/v1/jobs/{job}",
            get(crate::packs::gallery::receipt),
        )
        .route(
            "/_screen/pack-gallery/v1/preview/{id}",
            get(crate::packs::gallery::preview),
        )
        .layer(middleware::from_fn(headers))
        .with_state(state)
}

async fn headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert("cache-control", axum::http::HeaderValue::from_static("no-store"));
    response
        .headers_mut()
        .insert("referrer-policy", axum::http::HeaderValue::from_static("no-referrer"));
    response
}

pub(crate) fn authorized(core: &Core, uri: &Uri) -> bool {
    let Ok(Query(pairs)) = Query::<Vec<(String, String)>>::try_from_uri(uri) else {
        return false;
    };
    let mut tokens = pairs.iter().filter(|(name, _)| name == "token");
    let Some((_, token)) = tokens.next() else {
        return false;
    };
    tokens.next().is_none() && core.authorized(token)
}

async fn index(State(state): State<HttpState>) -> Response {
    screen_assets::index_with_settings(state.settings.is_some(), state.wifi.is_some(), &state.build)
}

impl HttpState {
    pub(crate) fn settings_dispatch(&self) -> SettingsDispatch {
        SettingsDispatch {
            core: self.core.clone(),
            stop: self.stop.clone(),
            drain: self.drain.clone(),
            host: self.settings.clone(),
        }
    }
}

async fn events(
    State(state): State<HttpState>,
    Extension(cancel): Extension<watch::Sender<bool>>,
    request: Request,
) -> Response {
    let mut core = state.core.lock().await;
    if !authorized(&core, request.uri()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if *state.stop.borrow() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let uri = request.uri();
    let Some(client) = core.attach_streams(
        cancel,
        crate::screen_mouth::wanted(uri),
        crate::caption::wanted(uri),
        crate::screen_stream::a2ui::wanted(uri),
    ) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    drop(core);
    let frames = stream::unfold(
        (client, state.stop, state.drain),
        |(mut client, stop, drain)| async move {
            if drain.borrow().is_some() {
                client.frames.close();
            }
            tokio::select! {
                biased;
                () = cancelled(stop.clone()) => None,
                () = cancelled(client.cancelled.clone()) => None,
                () = crate::draining(drain.clone()), if !client.frames.is_closed() => {
                    client.frames.close();
                    client.frames.recv().await.map(|wire| (Ok::<_, Infallible>(wire.event()), (client, stop, drain)))
                },
                frame = client.frames.recv() => frame.map(|wire| (Ok::<_, Infallible>(wire.event()), (client, stop, drain))),
            }
        },
    );
    Sse::new(frames).into_response()
}

async fn actions_post(State(state): State<HttpState>, request: Request) -> Response {
    let (uri, bytes) = match json_body(&state, request).await {
        Ok(body) => body,
        Err(refused) => return refused.into_response(),
    };
    let Ok(action) = serde_json::from_slice::<UiAction>(&bytes) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let core = state.core.lock().await;
    if !authorized(&core, &uri) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if *state.stop.borrow() || state.actions.try_send(action).is_err() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    StatusCode::NO_CONTENT.into_response()
}

/// The page's A2UI messages (ADR 0044), under the same checks as `/actions`.
async fn a2ui_post(State(state): State<HttpState>, request: Request) -> Response {
    let (uri, bytes) = match json_body(&state, request).await {
        Ok(body) => body,
        Err(refused) => return refused.into_response(),
    };
    let Some(message) = crate::screen_stream::a2ui::read(&bytes) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let core = state.core.lock().await;
    if !authorized(&core, &uri) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if *state.stop.borrow() || state.a2ui.try_send(message).is_err() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    StatusCode::NO_CONTENT.into_response()
}

/// An authorized, same-origin JSON body of at most 64 KiB, or the refusal.
pub(crate) async fn json_body(state: &HttpState, request: Request) -> Result<(Uri, axum::body::Bytes), StatusCode> {
    {
        let core = state.core.lock().await;
        if !authorized(&core, request.uri()) {
            return Err(StatusCode::UNAUTHORIZED);
        }
    }
    if request
        .headers()
        .get("origin")
        .is_some_and(|origin| origin != state.origin.as_str())
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if !request
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
        })
    {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let uri = request.uri().clone();
    let bytes = tokio::select! {
        biased;
        () = cancelled(state.stop.clone()) => return Err(StatusCode::SERVICE_UNAVAILABLE),
        bytes = to_bytes(request.into_body(), 65536) => bytes,
    };
    bytes
        .map(|bytes| (uri, bytes))
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use echo_contracts::secret::Secret;
    use echo_screen_contract::{
        UiState,
        mouth::{MouthBatch, MouthSample, MouthVowel},
    };
    use futures_util::StreamExt;

    #[tokio::test]
    async fn mouth_payloads_keep_sse_bytes_and_frame_sequence_through_drain() {
        let core = Arc::new(Mutex::new(Core::new(&Secret::new("synthetic-screen-pair".into()))));
        let (_stop, stop_rx) = watch::channel(false);
        let (drain, drain_rx) = watch::channel(None);
        let state = HttpState {
            core: core.clone(),
            actions: mpsc::channel(1).0,
            a2ui: mpsc::channel(1).0,
            stage: mpsc::channel(1).0,
            stop: stop_rx,
            drain: drain_rx,
            origin: "http://127.0.0.1:1".into(),
            build: "synthetic".into(),
            settings: None,
            wifi: None,
            emotes: crate::emotes::Shelf::default(),
            packs: Arc::default(),
            camera: None,
            camera_streams: None,
        };
        let request = Request::builder()
            .uri("/events?token=synthetic-screen-pair&mouth=1")
            .body(axum::body::Body::empty())
            .unwrap();
        let response = events(State(state), Extension(watch::channel(false).0), request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let sender = crate::MouthSender::new(core.clone());
        assert!(core.lock().await.publish(UiState::Listening));
        let samples = std::array::from_fn::<_, 6, _>(|index| MouthSample {
            at_ms: 1020 + u64::try_from(index).unwrap() * 20,
            open: u8::try_from(index * 10).unwrap(),
            vowel: MouthVowel::A,
        });
        for count in [0, 5, 6] {
            assert_eq!(sender.send_samples(1000, &samples[..count]), 1);
        }
        assert!(core.lock().await.publish(UiState::Speaking));
        core.lock().await.drain();
        drain.send_replace(Some(tokio::time::Instant::now()));
        assert_eq!(sender.send_samples(1200, &samples), 0);
        let mut body = response.into_body().into_data_stream();
        assert_eq!(
            body.next().await.unwrap().unwrap(),
            "data: {\"seq\":1,\"state\":{\"state\":\"listening\"}}\n\n"
        );
        for count in [0, 5, 6] {
            let json = serde_json::to_string(&MouthBatch {
                sent_ms: 1000,
                samples: samples[..count].to_vec(),
            })
            .unwrap();
            assert_eq!(
                body.next().await.unwrap().unwrap(),
                format!("event: mouth\ndata: {json}\n\n")
            );
        }
        assert_eq!(
            body.next().await.unwrap().unwrap(),
            "data: {\"seq\":2,\"state\":{\"state\":\"speaking\"}}\n\n"
        );
        assert!(body.next().await.is_none());
    }

    #[tokio::test]
    async fn queued_terminal_frame_drains_before_eof() {
        let core = Arc::new(Mutex::new(Core::new(&Secret::new("synthetic-screen-pair".into()))));
        let (_stop, stop_rx) = watch::channel(false);
        let (drain, drain_rx) = watch::channel(None);
        let state = HttpState {
            core: core.clone(),
            actions: mpsc::channel(1).0,
            a2ui: mpsc::channel(1).0,
            stage: mpsc::channel(1).0,
            stop: stop_rx,
            drain: drain_rx,
            origin: "http://127.0.0.1:1".into(),
            build: "synthetic".into(),
            settings: None,
            packs: Arc::default(),
            camera: None,
            camera_streams: None,
            wifi: None,
            emotes: crate::emotes::Shelf::default(),
        };
        let request = Request::builder()
            .uri("/events?token=synthetic-screen-pair")
            .body(axum::body::Body::empty())
            .unwrap();
        let response = events(State(state), Extension(watch::channel(false).0), request).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(core.lock().await.publish(UiState::Error {
            message: "synthetic terminal".into(),
            relink: false,
        }));
        core.lock().await.drain();
        drain.send_replace(Some(tokio::time::Instant::now()));
        let mut body = response.into_body().into_data_stream();
        let frame = body.next().await.unwrap().unwrap();
        assert_eq!(
            std::str::from_utf8(&frame).unwrap(),
            "data: {\"seq\":1,\"state\":{\"state\":\"error\",\"message\":\"synthetic terminal\",\"relink\":false}}\n\n"
        );
        assert!(body.next().await.is_none());
    }

    #[tokio::test]
    async fn pending_terminal_frame_is_discarded_on_revocation_or_cancellation() {
        for revoked in [true, false] {
            let core = Arc::new(Mutex::new(Core::new(&Secret::new("synthetic-screen-pair".into()))));
            let (stop, stop_rx) = watch::channel(false);
            let (drain, drain_rx) = watch::channel(None);
            let state = HttpState {
                core: core.clone(),
                actions: mpsc::channel(1).0,
                a2ui: mpsc::channel(1).0,
                stage: mpsc::channel(1).0,
                stop: stop_rx,
                drain: drain_rx,
                origin: "http://127.0.0.1:1".into(),
                build: "synthetic".into(),
                settings: None,
                packs: Arc::default(),
                camera: None,
                camera_streams: None,
                wifi: None,
                emotes: crate::emotes::Shelf::default(),
            };
            let request = Request::builder()
                .uri("/events?token=synthetic-screen-pair")
                .body(axum::body::Body::empty())
                .unwrap();
            let response = events(State(state), Extension(watch::channel(false).0), request).await;
            assert_eq!(response.status(), StatusCode::OK);
            assert!(core.lock().await.publish(UiState::Listening));
            core.lock().await.drain();
            drain.send_replace(Some(tokio::time::Instant::now()));
            if revoked {
                core.lock().await.revoke();
            } else {
                stop.send_replace(true);
            }
            assert!(response.into_body().into_data_stream().next().await.is_none());
        }
    }
}
