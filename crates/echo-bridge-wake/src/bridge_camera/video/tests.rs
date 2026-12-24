//! The bus's video reader over the fake camera (T1), and over the screen
//! server's signed exchange with a synthetic app (T3).
use super::*;
use crate::bridge_camera::{
    Camera, Mute, MuteCuts, Shutter,
    own_tests::{FakeCamera, JPEG, own_camera},
};
use echo_contracts::secret::Secret;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

const VIDEO: VideoRequest = VideoRequest {
    max_fps: 30,
    kbps: 1_000,
};
const REQUEST: FrameRequest = FrameRequest {
    interval: JPEG_INTERVAL,
    max_bytes: 48_912,
    max_duration: Duration::from_mins(30),
    look: false,
    look_hz: None,
    frames: true,
};
const FAST: Duration = Duration::from_millis(500);
const KEY: [u8; 6] = [0, 0, 0, 1, 0x67, 0x42];
const DELTA: [u8; 6] = [0, 0, 0, 1, 0x41, 0x9a];

fn camera() -> (Arc<FakeCamera>, watch::Sender<bool>, FrameBus) {
    let (_, source) = own_camera(None);
    source.offer_video();
    let (muted, observed) = watch::channel(false);
    let camera = Camera {
        source: Some(source.clone()),
        mute: Mute::new(MuteCuts::Camera, observed),
        ..Camera::default()
    };
    (source, muted, FrameBus::new(Arc::new(camera), REQUEST))
}

fn intervals(source: &FakeCamera) -> Vec<u128> {
    let requests = source.requests.lock().unwrap();
    requests.iter().map(|request| request.interval.as_millis()).collect()
}

#[tokio::test(start_paused = true)]
async fn video_runs_beside_one_jpeg_a_second_and_readers_come_and_go_without_a_restart() {
    let (source, _muted, bus) = camera();
    let mut fast = bus.subscribe(FAST).unwrap();
    let mut video = bus.subscribe_video(VIDEO).unwrap();
    assert_eq!(*source.video_requests.lock().unwrap(), [VIDEO]);
    assert_eq!(
        bus.subscribe_video(VIDEO).err(),
        Some(VideoEnd::Stopped(StreamEnd::Unavailable)),
        "one video reader"
    );
    let late = bus.subscribe(FAST).unwrap();
    assert_eq!(
        intervals(&source),
        [500, 1_000],
        "the late reader takes the video's rate"
    );

    assert!(source.unit(1, true, &KEY) && source.unit(2, false, &DELTA));
    source.frame(1, &JPEG);
    let first = video.recv().await.unwrap();
    assert_eq!((first.seq, first.keyframe, first.data), (1, true, KEY.to_vec()));
    assert_eq!(video.recv().await.unwrap().seq, 2);
    assert_eq!(fast.recv().await.unwrap().seq, 1, "the newest JPEG still flows");
    assert!(video.request_rate(15) && video.link().keyframe() && video.request_keyframe());
    assert_eq!(source.video_asks(), [Some(15), None, None]);

    drop(late);
    assert_eq!((intervals(&source).len(), video.ended()), (2, None));
    drop(video);
    assert_eq!(
        intervals(&source),
        [500, 1_000, 500],
        "JPEG alone again, at its own rate"
    );
    assert_eq!(source.stops(), 2);
    drop(fast);
    let video = bus.subscribe_video(VIDEO).unwrap();
    drop(video);
    assert_eq!(
        (intervals(&source).len(), source.stops()),
        (4, 4),
        "the last reader stops the app"
    );
}

#[tokio::test(start_paused = true)]
async fn a_shutter_a_mute_and_a_lost_app_stop_queued_units_before_their_reason() {
    let (source, muted, bus) = camera();
    let stops: [(&dyn Fn(), StreamEnd); 3] = [
        (&|| source.close(), StreamEnd::Shuttered),
        (
            &|| {
                muted.send_replace(true);
            },
            StreamEnd::Muted,
        ),
        (&|| source.attach(false), StreamEnd::Unavailable),
    ];
    for (stop, end) in stops {
        let mut video = bus.subscribe_video(VIDEO).unwrap();
        assert!(source.unit(1, true, &KEY) && source.unit(2, false, &DELTA));
        assert_eq!(video.recv().await.unwrap().seq, 1);
        stop();
        for _ in 0..2 {
            assert_eq!(video.recv().await, Err(VideoEnd::Stopped(end)));
        }
        assert_eq!(video.ended(), Some(VideoEnd::Stopped(end)));
        assert_eq!(bus.subscribe_video(VIDEO).err(), Some(VideoEnd::Stopped(end)));
        source.set_shutter(Shutter::Open);
        muted.send_replace(false);
        source.attach(true);
    }
    // A reader already waiting is woken by the stop itself.
    let mut video = bus.subscribe_video(VIDEO).unwrap();
    let (ended, ()) = tokio::join!(video.recv(), async { source.close() });
    assert_eq!(ended, Err(VideoEnd::Stopped(StreamEnd::Shuttered)));
}

#[tokio::test(start_paused = true)]
async fn no_video_is_its_own_outcome_and_leaves_the_jpeg_stream_running() {
    let (_, old) = own_camera(None);
    let endpoint = Camera {
        source: Some(old.clone()),
        ..Camera::default()
    };
    let bus = FrameBus::new(Arc::new(endpoint), REQUEST);
    let mut frames = bus.subscribe(JPEG_INTERVAL).unwrap();
    let refused = VideoEnd::Unsupported(VideoUnsupported::App);
    assert_eq!(bus.subscribe_video(VIDEO).err(), Some(refused));
    old.frame(1, &JPEG);
    assert_eq!(frames.recv().await.unwrap().seq, 1);
    assert_eq!((intervals(&old).len(), old.stops()), (1, 0), "an older app: no restart");

    let (source, _muted, bus) = camera();
    for (word, why, reason) in [
        ("no_encoder", VideoUnsupported::NoEncoder, "video_no_encoder"),
        ("session", VideoUnsupported::Session, "video_session_refused"),
        ("encoder", VideoUnsupported::Encoder, "video_encoder_failed"),
    ] {
        let mut frames = bus.subscribe(JPEG_INTERVAL).unwrap();
        let mut video = bus.subscribe_video(VIDEO).unwrap();
        source.unit(1, true, &KEY);
        source.refuse_video(word);
        let end = video.recv().await.unwrap_err();
        assert_eq!((end, end.reason()), (VideoEnd::Unsupported(why), reason));
        source.frame(1, &JPEG);
        assert_eq!(frames.recv().await.unwrap().seq, 1);
    }
}

/// The app's side of the signed link, as `apps/echo-screen` speaks it.
struct App {
    http: reqwest::Client,
    origin: String,
    events: reqwest::Response,
    buffered: String,
}

const NONCE: &str = "0123456789abcdef0123456789abcdef";
const TOKEN: &str = "SYNTHETIC_VALUE";
const BATCH: &str = "application/x-echo-h264";

/// HMAC-SHA256 with the pairing's 32-byte key, as `camera/wire.rs` checks it.
fn sign(fields: &[&str]) -> String {
    let key = Sha256::digest(TOKEN.as_bytes());
    let pad = |byte: u8| -> Vec<u8> { (0..64).map(|i| key.get(i).copied().unwrap_or(0) ^ byte).collect() };
    let text = [&["echo-screen-camera/v1", "app", NONCE], fields].concat().join("\n");
    let inner = Sha256::digest([pad(0x36), text.into_bytes()].concat());
    hex::encode(Sha256::digest([pad(0x5c), inner.to_vec()].concat()))
}

impl App {
    async fn attach(port: u16) -> Self {
        let origin = format!("http://127.0.0.1:{port}"); // lint-rules: allow-literal the bound loopback listener
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let events = http
            .get(format!("{origin}/camera/v1/events"))
            .header("X-Echo-Camera-Nonce", NONCE)
            .header("X-Echo-Camera-Proof", sign(&["attach"]))
            .header("X-Echo-Camera-Video", "h264")
            .send()
            .await
            .unwrap();
        assert_eq!(events.status(), 200);
        let mut app = Self {
            http,
            origin,
            events,
            buffered: String::new(),
        };
        app.event("ready").await;
        app
    }

    async fn event(&mut self, expected: &str) -> Value {
        while !self.buffered.contains("\n\n") {
            let chunk = self.events.chunk().await.unwrap().unwrap();
            self.buffered.push_str(std::str::from_utf8(&chunk).unwrap());
        }
        let end = self.buffered.find("\n\n").unwrap();
        let event: String = self.buffered.drain(..end + 2).collect();
        let field = |prefix| event.lines().find_map(|line| line.strip_prefix(prefix)).unwrap();
        assert_eq!(field("event: "), expected);
        serde_json::from_str(field("data: ")).unwrap()
    }

    async fn post(&self, id: &str, content: &str, fields: &[&str], body: Vec<u8>) -> u16 {
        let digest = hex::encode(Sha256::digest(&body));
        self.http
            .post(format!("{}/camera/v1/frames/{id}", self.origin))
            .header("Content-Type", content)
            .header("X-Echo-Camera-Nonce", NONCE)
            .header("X-Echo-Camera-Seq", fields[2])
            .header("X-Echo-Camera-Proof", sign(&[fields, &[digest.as_str()]].concat()))
            .body(body)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    }
}

/// T3: a synthetic app over the real listener. A batch arrives whole and in
/// order, a refusal leaves the stream running, and a stopped stream takes nothing.
#[tokio::test]
async fn t3_signed_batches_cross_the_real_listener_into_the_bridge() {
    let (_states, input) = tokio::sync::mpsc::channel(1);
    let bind = ([127, 0, 0, 1], 0).into();
    let mut server = echo_screen_server::serve_with_camera(bind, Secret::new(TOKEN.into()), input, None, true)
        .await
        .unwrap();
    let exchange = server.camera().unwrap();
    let mut app = App::attach(server.bound_addr.port()).await;
    let (stream, mut video) = native(&exchange, "0", REQUEST, VIDEO).unwrap();
    let asked = app.event("stream").await;
    let id = asked["streamId"].as_str().unwrap();
    assert_eq!(
        (&asked["video"], &asked["fps"], &asked["kbps"], &asked["intervalMs"]),
        (&json!("h264"), &json!(30), &json!(1_000), &json!(1_000))
    );

    let unit = |flags: u8, micros: u64, data: &[u8]| {
        let length = u32::try_from(data.len()).unwrap().to_be_bytes();
        [&length[..], &[flags], &micros.to_be_bytes(), data].concat()
    };
    let body = [unit(1, 1_000_000, &KEY), unit(0, 1_033_333, &DELTA)].concat();
    let fields = ["video", id, "1", BATCH];
    let forged = ["frame", id, "1", BATCH];
    assert_eq!(app.post(id, BATCH, &forged, body.clone()).await, 401);
    assert_eq!(app.post(id, BATCH, &fields, body.clone()).await, 204);
    assert_eq!(app.post(id, BATCH, &fields, body.clone()).await, 409, "a replay");
    for (seq, keyframe, data, micros) in [(1, true, KEY, 1_000_000), (2, false, DELTA, 1_033_333)] {
        let expected = VideoUnit {
            seq,
            data: data.to_vec(),
            keyframe,
            captured_at: SystemTime::UNIX_EPOCH + Duration::from_micros(micros),
        };
        assert_eq!(poll_fn(|cx| (video.units)(cx)).await, Some(expected));
    }
    assert!(video.link.rate(15) && video.link.keyframe());
    assert_eq!(app.event("stream_video").await, json!({"fps": 15, "streamId": id}));
    assert_eq!(
        app.event("stream_video").await,
        json!({"keyframe": true, "streamId": id})
    );

    let report = ["frame", id, "1", "application/json", "", "", ""];
    let refusal = br#"{"video":"session"}"#.to_vec();
    assert_eq!(app.post(id, "application/json", &report, refusal).await, 204);
    assert_eq!(*video.refused.borrow(), Some("session"));
    assert_eq!(*stream.ended.borrow(), None, "the JPEG frames go on");

    drop(stream);
    assert_eq!(app.event("stream_stop").await, json!({"streamId": id}));
    let fields = ["video", id, "3", BATCH];
    assert_eq!(app.post(id, BATCH, &fields, body).await, 409);
    assert_eq!(poll_fn(|cx| (video.units)(cx)).await, None);
    assert!(!video.link.keyframe());
    server.shutdown().await.unwrap();
}
