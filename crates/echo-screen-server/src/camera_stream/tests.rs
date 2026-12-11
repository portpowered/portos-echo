//! T1: the page's camera stream routes through the real router against a fake
//! [`CameraStreams`]: pairing admission, each status the agreed interface
//! names, the frame limits and `no-store`. The open timeout runs on the
//! paused clock.
use super::{Bytes, CameraStreams, IceServer, StreamAnswer, StreamConfig, StreamError, StreamFuture, http};
use crate::screen_http::{HttpState, router};
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use echo_contracts::secret::Secret;
use hyper::service::Service;
use hyper_util::service::TowerToHyperService;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, watch};

const TOKEN: &str = "synthetic-screen-pair";
const ORIGIN: &str = "http://127.0.0.1:1";
const STUN: &str = "stun:stun.example.test:3478"; // lint-rules: allow-literal synthetic ICE server, never contacted

/// Surface `shown` answers, `gone` is not shown, `refused` is refused and
/// `slow` never answers; session `live` takes frames.
#[derive(Default)]
struct Fake {
    ended: Mutex<Vec<String>>,
    frames: Mutex<Vec<usize>>,
}

impl CameraStreams for Fake {
    fn config<'a>(&'a self, surface: &'a str, _: &'a str) -> StreamFuture<'a, Result<StreamConfig, StreamError>> {
        Box::pin(async move {
            match surface {
                "shown" => Ok(StreamConfig {
                    ice_servers: vec![IceServer {
                        urls: vec![STUN.into()],
                    }],
                }),
                _ => Err(StreamError::NotShown),
            }
        })
    }

    fn open<'a>(
        &'a self,
        surface: &'a str,
        component: &'a str,
        sdp: String,
    ) -> StreamFuture<'a, Result<StreamAnswer, StreamError>> {
        Box::pin(async move {
            match surface {
                "shown" => Ok(StreamAnswer {
                    session: format!("s-{component}"),
                    sdp: format!("answer to {sdp}"),
                }),
                "refused" => Err(StreamError::Refused("synthetic refusal".into())),
                "slow" => std::future::pending().await,
                _ => Err(StreamError::NotShown),
            }
        })
    }

    fn end<'a>(&'a self, session: &'a str) -> StreamFuture<'a, ()> {
        Box::pin(async move { self.ended.lock().unwrap().push(session.into()) })
    }

    fn frame(&self, session: &str, jpeg: Bytes) -> Result<(), StreamError> {
        if session != "live" {
            return Err(StreamError::NotShown);
        }
        self.frames.lock().unwrap().push(jpeg.len());
        Ok(())
    }
}

/// The state, and the running server's stop signal the routes watch.
fn state(streams: Option<Arc<dyn CameraStreams>>) -> (HttpState, watch::Sender<bool>) {
    let (stop, stop_rx) = watch::channel(false);
    let state = HttpState {
        core: Arc::new(tokio::sync::Mutex::new(crate::Core::new(&Secret::new(TOKEN.into())))),
        actions: mpsc::channel(1).0,
        a2ui: mpsc::channel(1).0,
        stage: mpsc::channel(1).0,
        stop: stop_rx,
        drain: watch::channel(None).1,
        packs: Arc::default(),
        origin: ORIGIN.into(),
        build: "synthetic".into(),
        settings: None,
        camera: None,
        camera_streams: streams,
        wifi: None,
        emotes: crate::emotes::Shelf::default(),
        media: Arc::default(),
    };
    (state, stop)
}

/// Send one request through the router; answer its status and body, after
/// checking every answer is `no-store`.
async fn send(streams: Option<Arc<dyn CameraStreams>>, request: Request<Body>) -> (StatusCode, Bytes) {
    let (state, _running) = state(streams);
    let response = TowerToHyperService::new(router(state)).call(request).await.unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let status = response.status();
    (status, to_bytes(response.into_body(), usize::MAX).await.unwrap())
}

fn post(path: &str, content_type: &str, body: impl Into<Body>) -> Request<Body> {
    Request::post(format!("{path}?token={TOKEN}"))
        .header("content-type", content_type)
        .header("origin", ORIGIN)
        .body(body.into())
        .unwrap()
}

fn open(surface: &str) -> Request<Body> {
    let body = json!({"surface": surface, "component": "cam", "sdp": "v=0 offer"}).to_string();
    post("/camera-stream/session", "application/json", body)
}

fn json_of(body: &Bytes) -> Value {
    serde_json::from_slice(body).unwrap()
}

fn fake() -> (Arc<Fake>, Option<Arc<dyn CameraStreams>>) {
    let fake = Arc::new(Fake::default());
    (fake.clone(), Some(fake))
}

#[tokio::test]
async fn camera_stream_routes_need_pairing_token() {
    let (fake, streams) = fake();
    for (method, path) in [
        ("GET", "/camera-stream/config?surface=shown&component=cam"),
        ("GET", "/camera-stream/config?surface=shown&component=cam&token=wrong"),
        ("POST", "/camera-stream/session"),
        ("POST", "/camera-stream/session/live/end"),
        ("POST", "/camera-stream/session/live/frame"),
    ] {
        let request = Request::builder().method(method).uri(path).body(Body::empty()).unwrap();
        assert_eq!(
            send(streams.clone(), request).await.0,
            StatusCode::UNAUTHORIZED,
            "{path}"
        );
    }
    assert!(fake.ended.lock().unwrap().is_empty());
}

#[tokio::test]
async fn config_returns_ice_servers() {
    let (_, streams) = fake();
    let uri = format!("/camera-stream/config?surface=shown&component=cam&token={TOKEN}");
    let (status, body) = send(streams.clone(), Request::get(uri).body(Body::empty()).unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json_of(&body), json!({"iceServers": [{"urls": [STUN]}]}));
    let uri = format!("/camera-stream/config?surface=gone&component=cam&token={TOKEN}");
    let request = Request::get(uri).body(Body::empty()).unwrap();
    assert_eq!(send(streams, request).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn session_returns_answer() {
    let (_, streams) = fake();
    let (status, body) = send(streams, open("shown")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json_of(&body),
        json!({"session": "s-cam", "sdp": "answer to v=0 offer"})
    );
}

#[tokio::test]
async fn session_not_shown_is_404() {
    let (_, streams) = fake();
    assert_eq!(send(streams, open("gone")).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn session_refused_is_502() {
    let (_, streams) = fake();
    let (status, body) = send(streams, open("refused")).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(json_of(&body), json!({"error": "synthetic refusal"}));
}

#[tokio::test(start_paused = true)]
async fn session_timeout_is_504() {
    let (_, streams) = fake();
    let started = tokio::time::Instant::now();
    assert_eq!(send(streams, open("slow")).await.0, StatusCode::GATEWAY_TIMEOUT);
    assert_eq!(started.elapsed(), http::OPEN_TIMEOUT);
}

#[tokio::test]
async fn end_is_idempotent_204() {
    let (fake, streams) = fake();
    for _ in 0..2 {
        let request = post("/camera-stream/session/live/end", "text/plain", Body::empty());
        assert_eq!(send(streams.clone(), request).await.0, StatusCode::NO_CONTENT);
    }
    assert_eq!(*fake.ended.lock().unwrap(), ["live", "live"]);
}

#[tokio::test]
async fn frame_too_large_is_413() {
    let (fake, streams) = fake();
    for (size, expected) in [
        (http::MAX_FRAME_BYTES, StatusCode::NO_CONTENT),
        (http::MAX_FRAME_BYTES + 1, StatusCode::PAYLOAD_TOO_LARGE),
    ] {
        let request = post("/camera-stream/session/live/frame", "image/jpeg", vec![0xff; size]);
        assert_eq!(send(streams.clone(), request).await.0, expected);
    }
    assert_eq!(*fake.frames.lock().unwrap(), [http::MAX_FRAME_BYTES]);
    let request = post("/camera-stream/session/ended/frame", "image/jpeg", vec![0xff; 4]);
    assert_eq!(send(streams, request).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn frame_wrong_type_is_415() {
    let (fake, streams) = fake();
    let request = post("/camera-stream/session/live/frame", "image/png", vec![0xff; 4]);
    assert_eq!(send(streams, request).await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert!(fake.frames.lock().unwrap().is_empty());
}

#[tokio::test]
async fn no_camera_streams_means_404() {
    for request in [
        Request::get(format!(
            "/camera-stream/config?surface=shown&component=cam&token={TOKEN}"
        ))
        .body(Body::empty())
        .unwrap(),
        open("shown"),
        post("/camera-stream/session/live/end", "text/plain", Body::empty()),
        post("/camera-stream/session/live/frame", "image/jpeg", vec![0xff; 4]),
    ] {
        assert_eq!(send(None, request).await.0, StatusCode::NOT_FOUND);
    }
}
