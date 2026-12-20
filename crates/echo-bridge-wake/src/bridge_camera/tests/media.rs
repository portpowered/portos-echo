//! T3: admitted own snapshots and the passive paired reads use the real media store.
use super::own_tests::{COMPACT, FULL, JPEG, own_camera};
use super::stream::{FrameBus, FrameRequest};
use super::{OwnCamera, Shutter};
use crate::{
    bridge_trace::Trace,
    media::{MediaFiles, MediaPath},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use echo_config::{AgentTools, BridgeConfig, HomeConfig};
use echo_contracts::secret::Secret;
use echo_core_api::{Clock, SystemClock};
use echo_screen_contract::UiState;
use echo_screen_server::{ScreenServer, media::Providers};
use reqwest::{Client, Response, StatusCode, Url};
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};
use tokio::{sync::mpsc, time::Instant};

async fn listener(store: MediaFiles, camera: Option<OwnCamera>) -> (ScreenServer, mpsc::Sender<UiState>) {
    let (send, states) = mpsc::channel(1);
    let server = echo_screen_server::serve(
        ([127, 0, 0, 1], 0).into(),
        Secret::new("synthetic-own-media".into()),
        states,
    )
    .await
    .unwrap();
    assert!(server.set_media(Providers {
        files: Some(Arc::new(store)),
        camera: camera.map(|camera| Arc::new(camera) as Arc<dyn echo_screen_server::media::LatestFrame>),
        camera_check: None,
    }));
    (server, send)
}

async fn get(client: &Client, server: &ScreenServer, route: &str) -> Response {
    let mut base = Url::parse("http://127.0.0.1").unwrap();
    base.set_port(Some(server.bound_addr.port())).unwrap();
    let mut url = base.join(route).unwrap();
    url.query_pairs_mut().append_pair("token", "synthetic-own-media");
    client.get(url).send().await.unwrap()
}

fn bus(own: &OwnCamera) -> FrameBus {
    let vision = echo_config::VisionConfig {
        stream: true,
        ..echo_config::VisionConfig::default()
    };
    FrameBus::new(
        own.clone().with_vision(&vision, true).vision().unwrap().0,
        FrameRequest {
            look: false,
            look_hz: None,
            frames: true,
            interval: Duration::from_secs(1),
            max_bytes: 48_912,
            max_duration: Duration::from_secs(60),
        },
    )
}

async fn assert_jpeg(response: Response, expected: &[u8]) {
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "image/jpeg");
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(response.bytes().await.unwrap().as_ref(), expected);
}

#[tokio::test(start_paused = true)]
async fn snapshot_saves_photo_and_returns_path() {
    let home = tempfile::tempdir().unwrap();
    let store = MediaFiles::new(home.path());
    let trace_file = home.path().join("trace");
    let trace = Trace::open(&trace_file, "api_key").unwrap();
    let (own, camera) = own_camera(Some(FULL));
    let own = own.with_media(store.clone());
    let (mut screen, _states) = listener(store, Some(own.clone())).await;
    let client = Client::builder().pool_max_idle_per_host(0).build().unwrap();
    let still = own.serve(COMPACT, json!({}), Some(&trace)).await;
    let still = photo(home.path(), &still, &JPEG);
    assert_jpeg(get(&client, &screen, &still).await, &JPEG).await;
    assert_eq!(camera.captures(), 1);

    let bus = bus(&own);
    let mut frames = bus.subscribe(Duration::from_secs(1)).unwrap();
    let frame = [0xff, 0xd8, 0xff, 0xfe, 0, 3, b'x', 0xff, 0xd9];
    camera.frame(1, &frame);
    assert_eq!(frames.recv().await.unwrap().jpeg, frame);
    let streamed = own.serve(COMPACT, json!({}), Some(&trace)).await;
    let streamed = photo(home.path(), &streamed, &frame);
    assert_ne!(still, streamed);
    assert_jpeg(get(&client, &screen, &streamed).await, &frame).await;
    assert_eq!(camera.captures(), 1);
    assert_media_saved_rows(&trace_file);
    screen.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn media_tick_sweeps_at_each_minute() {
    let home = tempfile::tempdir().unwrap();
    let store = MediaFiles::new(home.path());
    let now = crate::bridge_time::now();
    let hour = Duration::from_secs(3600);
    let expired = store.save_photo(b"old JPEG", now - hour * 25).unwrap();
    let retained = store.save_photo(&JPEG, now - hour * 23).unwrap();
    let (mut screen, _states) = listener(store.clone(), None).await;
    let client = Client::builder().pool_max_idle_per_host(0).build().unwrap();
    assert_jpeg(get(&client, &screen, &expired.url).await, b"old JPEG").await;

    let mut config = BridgeConfig::from_toml_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/bridge.echo.toml"
    )))
    .unwrap();
    config.home = Some(HomeConfig {
        dir: home.path().into(),
        agent_tools: AgentTools::default(),
    });
    let trace = Trace::open_for_voice(&home.path().join("trace"), config.live.mode, None, Some(&config)).unwrap();
    tokio::task::yield_now().await;
    advance_to_sweep(&expired).await;
    let expired_next = store.save_photo(b"second old JPEG", now - hour * 26).unwrap();
    advance_to_sweep(&expired_next).await;

    assert_missing(get(&client, &screen, &expired.url).await).await;
    assert_missing(get(&client, &screen, &expired_next.url).await).await;
    assert_jpeg(get(&client, &screen, &retained.url).await, &JPEG).await;
    trace.finish().unwrap();
    screen.shutdown().await.unwrap();
}

async fn advance_to_sweep(expired: &MediaPath) {
    tokio::time::advance(Duration::from_secs(59)).await;
    tokio::task::yield_now().await;
    assert!(expired.file.is_file());
    tokio::time::advance(Duration::from_secs(1)).await;
    let watchdog = SystemClock.now().monotonic + Duration::from_secs(2);
    while expired.file.is_file() {
        assert!(SystemClock.now().monotonic < watchdog, "minute sweep did not finish");
        tokio::task::yield_now().await;
    }
}

fn assert_media_saved_rows(trace_file: &Path) {
    let rows: Vec<Value> = std::fs::read_to_string(trace_file)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == "media.saved")
        .collect();
    assert_eq!(rows.len(), 2);
    for mut row in rows {
        row.as_object_mut().unwrap().remove("elapsed_ms");
        assert_eq!(
            row,
            json!({"event":"media.saved","kind":"photo","provider_auth_mode":"api_key"})
        );
    }
}

fn photo(home: &Path, result: &echo_agent_api::ToolResult, jpeg: &[u8]) -> String {
    assert!(!result.is_error);
    assert_eq!(
        result.content[1],
        json!({"type":"image","data":STANDARD.encode(jpeg),"mimeType":"image/jpeg"})
    );
    let text: Value = serde_json::from_str(result.content[0]["text"].as_str().unwrap()).unwrap();
    let body = &text["results"][0]["message"]["body"];
    let time = body["timeOfSample"].as_str().unwrap().replace(['-', ':'], "");
    let url = body["url"].as_str().unwrap();
    let name = url.strip_prefix("/media/photos/").unwrap();
    let suffix = name
        .strip_prefix(&format!("p-{time}-"))
        .unwrap()
        .strip_suffix(".jpg")
        .unwrap();
    assert_eq!(suffix.len(), 4);
    assert!(suffix.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let path = home.join("media/photos").join(name);
    assert_eq!(body["path"], json!(path));
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::read(path).unwrap(), jpeg);
    url.to_owned()
}

#[tokio::test]
async fn snapshot_media_write_failure_returns_safe_refusal() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("media"), b"blocks media directory creation").unwrap();
    let (own, camera) = own_camera(Some(FULL));
    let path = home.path().join("trace");
    let trace = Trace::open(&path, "api_key").unwrap();
    let result = own
        .with_media(MediaFiles::new(home.path()))
        .serve(COMPACT, json!({}), Some(&trace))
        .await;
    assert!(result.is_error);
    assert_eq!(camera.captures(), 1);
    let error: Value = serde_json::from_str(result.content[0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(error["details"]["providerCode"], "CAMERA_ERROR");
    assert_eq!(error.get("path"), None);
    assert_eq!(error.get("url"), None);
    assert_eq!(result.content.as_array().unwrap().len(), 1);
    assert!(!std::fs::read_to_string(path).unwrap().contains("media.saved"));
}

#[tokio::test(start_paused = true)]
async fn latest_jpg_404_when_shuttered() {
    let home = tempfile::tempdir().unwrap();
    let (own, camera) = own_camera(Some(FULL));
    let bus = bus(&own);
    let (mut screen, _states) = listener(MediaFiles::new(home.path()), Some(own)).await;
    let client = Client::builder().pool_max_idle_per_host(0).build().unwrap();
    assert_latest_missing(&client, &screen).await;
    assert_eq!(camera.requests.lock().unwrap().len(), 0);
    let mut frames = bus.subscribe(Duration::from_secs(1)).unwrap();
    for (seq, bytes) in [(1, b"first".as_slice()), (2, &JPEG)] {
        camera.frame(seq, bytes);
        assert_eq!(frames.recv().await.unwrap().seq, seq);
    }
    assert_jpeg(get(&client, &screen, "/camera/latest.jpg").await, &JPEG).await;
    tokio::time::advance(Duration::from_secs(2)).await;
    assert_latest_missing(&client, &screen).await;
    for (index, shutter) in [Shutter::Closed, Shutter::Unknown].into_iter().enumerate() {
        camera.frame(3, &JPEG);
        assert_eq!(frames.recv().await.unwrap().seq, 3);
        camera.set_shutter(shutter);
        assert_latest_missing(&client, &screen).await;
        camera.set_shutter(Shutter::Open);
        assert_latest_missing(&client, &screen).await;
        frames = bus.subscribe(Duration::from_secs(1)).unwrap();
        let bytes = [u8::try_from(index).unwrap(); 4];
        camera.frame(2, &bytes);
        assert_eq!(frames.recv().await.unwrap().jpeg, bytes);
        assert_jpeg(get(&client, &screen, "/camera/latest.jpg").await, &bytes).await;
    }
    assert_eq!(camera.captures(), 0);
    assert_eq!(camera.requests.lock().unwrap().len(), 3);
    screen.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn t3_latest_jpg_park_policy_hides_an_already_queued_frame() {
    let home = tempfile::tempdir().unwrap();
    let world = crate::bridge_world::Controller::new();
    let run = crate::bridge_world::scope(world.clone(), None, async {
        crate::bridge_world::SessionPort::open(Instant::now(), None).unwrap()
    })
    .await;
    let (own, camera) = own_camera(Some(FULL));
    let bus = bus(&own);
    let (mut screen, _states) = listener(MediaFiles::new(home.path()), Some(own.with_screen_world(world))).await;
    let client = Client::builder().pool_max_idle_per_host(0).build().unwrap();
    let mut frames = bus.subscribe(Duration::from_secs(1)).unwrap();
    camera.frame(1, &JPEG);
    assert_eq!(frames.recv().await.unwrap().seq, 1);
    assert_jpeg(get(&client, &screen, "/camera/latest.jpg").await, &JPEG).await;
    assert!(run.park(Instant::now() + Duration::from_mins(1)).is_some());
    assert_latest_missing(&client, &screen).await;
    assert_eq!(camera.captures(), 0);
    screen.shutdown().await.unwrap();
}

async fn assert_latest_missing(client: &Client, screen: &ScreenServer) {
    assert_missing(get(client, screen, "/camera/latest.jpg").await).await;
}

async fn assert_missing(response: Response) {
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(response.bytes().await.unwrap().is_empty());
}
