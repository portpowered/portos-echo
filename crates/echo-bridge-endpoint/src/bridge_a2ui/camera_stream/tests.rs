//! The bridge's live views with a fake upstream source on a paused clock:
//! one upstream per camera for every page, its linger, renewal, death and
//! close, and `screen_camera_frame`. `source_tests` covers the Port OS signalling.
use super::{
    frames::Frames,
    source::{Held, Session, Source},
    *,
};
use crate::bridge_a2ui::tools;
use crate::bridge_trace::Trace;
use echo_contracts::secret::Secret;
use echo_media::{Fanout, Feed, RtpPacket};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::watch;

const ECHO: &str = "urn:portos:echo:a2ui:catalog:v1";
const BASIC: &str = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json"; // lint-rules: allow-literal A2UI basic catalog identifier, never fetched
const DOOR: &str = "me/ep/AAAAAAAAAAAAAAAAAAAAAA";
const YARD: &str = "me/ep/BBBBBBBBBBBBBBBBBBBBBB";

/// Starts numbered sessions that last 300 s and send a packet a second
/// unless `quiet`; answers every page.
#[derive(Default)]
struct Fake {
    started: Mutex<Vec<String>>,
    stopped: Mutex<Vec<String>>,
    hang: AtomicBool,
    fail: AtomicBool,
    quiet: Arc<AtomicBool>,
    hangups: Mutex<Vec<watch::Sender<bool>>>,
}

/// A session's camera: a packet a second until the session is dropped.
fn sending(feed: Feed, quiet: Arc<AtomicBool>) -> Abort {
    Abort::new(tokio::spawn(async move {
        let mut packet = RtpPacket::default();
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            packet.header.sequence_number = packet.header.sequence_number.wrapping_add(1);
            if !quiet.load(Ordering::Relaxed) {
                feed.push(packet.clone());
            }
        }
    }))
}

impl Fake {
    /// The newest session's camera hangs up.
    fn hang_up(&self) {
        self.hangups.lock().unwrap().last().unwrap().send_replace(true);
    }

    fn started(&self) -> Vec<String> {
        self.started.lock().unwrap().clone()
    }

    fn stopped(&self) -> Vec<String> {
        self.stopped.lock().unwrap().clone()
    }
}

impl Source for Fake {
    fn start<'a>(&'a self, endpoint: &'a str, feed: Feed) -> StreamFuture<'a, Result<Session, StreamError>> {
        Box::pin(async move {
            if self.hang.load(Ordering::Relaxed) {
                std::future::pending::<()>().await;
            }
            if self.fail.load(Ordering::Relaxed) {
                return Err(StreamError::Refused("The camera is busy.".into()));
            }
            let mut started = self.started.lock().unwrap();
            let id = format!("{endpoint}#{}", started.len() + 1);
            started.push(id.clone());
            let (hangup, ended) = watch::channel(false);
            self.hangups.lock().unwrap().push(hangup);
            Ok(Session {
                id,
                lasts: Duration::from_secs(300),
                ended,
                held: Box::new(sending(feed, self.quiet.clone())),
            })
        })
    }

    fn stop<'a>(&'a self, _endpoint: &'a str, session: Session) -> StreamFuture<'a, ()> {
        Box::pin(async move { self.stopped.lock().unwrap().push(session.id) })
    }

    fn subscribe<'a>(&'a self, _: &'a Fanout, offer: &'a str) -> StreamFuture<'a, Result<(Held, String), StreamError>> {
        Box::pin(async move { Ok((Box::new(()) as Held, format!("answer to {offer}"))) })
    }
}

struct World {
    a2ui: A2ui,
    streams: Arc<Streams>,
    fake: Arc<Fake>,
    _server: echo_screen_server::ScreenServer,
    _states: tokio::sync::mpsc::Sender<echo_screen_contract::UiState>,
    trace: std::path::PathBuf,
    _root: tempfile::TempDir,
}

async fn world() -> World {
    let (states, receiver) = tokio::sync::mpsc::channel(1);
    let server = echo_screen_server::serve(
        ([127, 0, 0, 1], 0).into(),
        Secret::new("synthetic-pair".into()),
        receiver,
    )
    .await
    .unwrap();
    let streams = Streams::new();
    let a2ui = A2ui::new(server.a2ui(), 3600).with_camera(streams.clone());
    let fake = Arc::new(Fake::default());
    streams.attach_source(fake.clone());
    let root = tempfile::tempdir().unwrap();
    let trace = root.path().join("trace");
    a2ui.attach_trace(Trace::open(&trace, "api_key").unwrap());
    World {
        a2ui,
        streams,
        fake,
        _server: server,
        _states: states,
        trace,
        _root: root,
    }
}

/// A surface with a live view of each endpoint, `door` and `yard` by id.
fn cameras(surface: &str, endpoints: &[&str]) -> Value {
    let ids = ["door", "yard"];
    let children: Vec<&str> = ids[..endpoints.len()].to_vec();
    let mut components = vec![json!({"id":"root","component":"Column","children":children})];
    for (id, endpoint) in ids.iter().zip(endpoints) {
        components.push(
            json!({"id":id,"component":"CameraStream","@catalogId":ECHO,"endpoint":endpoint,"label":"Front door"}),
        );
    }
    json!([
        {"version":"1.0","createSurface":{"surfaceId":surface,"catalogId":BASIC}},
        {"version":"1.0","updateComponents":{"surfaceId":surface,"components":components}}
    ])
}

impl World {
    async fn render(&self, messages: Value) {
        let result = self
            .a2ui
            .call_tool(tools::RENDER, &json!({ "messages": messages }))
            .await
            .unwrap();
        assert!(!result.is_error, "{}", result.content);
    }

    async fn open(&self, surface: &str, component: &str) -> Result<StreamAnswer, StreamError> {
        self.streams
            .open(surface, component, format!("offer {component}"))
            .await
    }

    fn rows(&self, event: &str) -> Vec<Value> {
        std::fs::read_to_string(&self.trace)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|row| row["event"] == event)
            .collect()
    }

    fn reasons(&self) -> Vec<Value> {
        self.rows("camera_stream.end")
            .iter()
            .map(|row| row["reason"].clone())
            .collect()
    }

    async fn look(&self) -> (String, Value) {
        let result = self.a2ui.call_tool(tools::CAMERA_FRAME, &json!({})).await.unwrap();
        let outcome = self.rows("camera_stream.frame_tool").last().unwrap()["outcome"].clone();
        (outcome.as_str().unwrap().to_owned(), result.content)
    }
}

/// Let spawned closes run.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(1)).await;
}

#[tokio::test(start_paused = true)]
async fn two_pages_share_one_upstream_that_lingers_ten_seconds_after_the_last_leaves() {
    let world = world().await;
    world.render(cameras("live", &[DOOR, DOOR])).await;
    let config = world.streams.config("live", "door").await.unwrap();
    assert_eq!(serde_json::to_value(config).unwrap(), json!({"iceServers":[]}));
    let (door, yard) = tokio::join!(world.open("live", "door"), world.open("live", "yard"));
    let (door, yard) = (door.unwrap(), yard.unwrap());
    assert_eq!(
        (door.sdp.as_str(), yard.sdp.as_str()),
        ("answer to offer door", "answer to offer yard")
    );
    assert_ne!(door.session, yard.session);
    assert_eq!(
        world.fake.started(),
        [format!("{DOOR}#1")],
        "opened once for both pages"
    );
    world.streams.end(&door.session).await;
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(world.fake.stopped(), Vec::<String>::new(), "one page still watches");
    world.streams.end(&yard.session).await;
    tokio::time::sleep(Duration::from_millis(9_990)).await;
    assert_eq!(world.fake.stopped(), Vec::<String>::new());
    // A page back within the linger keeps the upstream.
    let back = world.open("live", "door").await.unwrap();
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(world.fake.stopped(), Vec::<String>::new());
    world.streams.end(&back.session).await;
    tokio::time::sleep(Duration::from_millis(10_001)).await;
    assert_eq!(world.fake.stopped(), [format!("{DOOR}#1")]);
    assert_eq!(world.reasons(), [json!("closed"), json!("closed"), json!("closed")]);
    let upstream = world.rows("camera_stream.upstream");
    let events: Vec<_> = upstream
        .iter()
        .map(|row| (row["step"].clone(), row["outcome"].clone()))
        .collect();
    assert_eq!(
        events,
        [(json!("open"), json!("opened")), (json!("close"), json!("idle"))]
    );
    let opens = world.rows("camera_stream.open");
    assert!(
        opens
            .iter()
            .all(|row| row["outcome"] == "answered" && row["ms"].is_u64())
    );
    let text = std::fs::read_to_string(&world.trace).unwrap();
    for secret in [DOOR, "offer door", "Front door", &door.session] {
        assert!(!text.contains(secret), "the trace holds no {secret}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_renewal_swaps_the_session_and_keeps_the_pages() {
    let world = world().await;
    world.render(cameras("live", &[DOOR])).await;
    let page = world.open("live", "door").await.unwrap();
    tokio::time::sleep(Duration::from_secs(269)).await;
    assert_eq!(world.fake.started().len(), 1);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(world.fake.started(), [format!("{DOOR}#1"), format!("{DOOR}#2")]);
    assert_eq!(
        world.fake.stopped(),
        [format!("{DOOR}#1")],
        "the old session ends at the camera"
    );
    assert_eq!(
        world.streams.frame(&page.session, Bytes::from_static(b"jpeg")),
        Ok(()),
        "the page stays"
    );
    assert_eq!(world.reasons(), Vec::<Value>::new());
    tokio::time::sleep(Duration::from_secs(270)).await;
    assert_eq!(world.fake.started().len(), 3, "renewed again before the next ends");
}

#[tokio::test(start_paused = true)]
async fn a_quiet_camera_reopens_once_and_a_second_death_soon_ends_its_pages_as_preempted() {
    let world = world().await;
    world.render(cameras("live", &[DOOR])).await;
    let page = world.open("live", "door").await.unwrap();
    world.streams.frame(&page.session, Bytes::from_static(b"jpeg")).unwrap();
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    world.fake.quiet.store(true, Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(9_400)).await;
    assert_eq!(
        world.fake.started().len(),
        1,
        "video stopped at 1 s: not yet 10 s quiet"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        world.fake.started(),
        [format!("{DOOR}#1"), format!("{DOOR}#2")],
        "reopened once"
    );
    world.fake.quiet.store(false, Ordering::Relaxed);
    assert_eq!(
        world.look().await.0,
        "no_frame",
        "the frozen frame went with the upstream"
    );
    assert_eq!(world.reasons(), Vec::<Value>::new(), "the page stays across the reopen");
    settle().await;
    assert_eq!(world.fake.stopped(), [format!("{DOOR}#1")]);
    world.fake.hang_up();
    settle().await;
    assert_eq!(world.reasons(), [json!("preempted")]);
    assert_eq!(world.fake.stopped(), [format!("{DOOR}#1"), format!("{DOOR}#2")]);
    assert_eq!(
        world.streams.frame(&page.session, Bytes::from_static(b"jpeg")),
        Err(StreamError::NotShown)
    );
    assert_eq!(world.look().await.0, "no_stream");
    let steps: Vec<_> = world
        .rows("camera_stream.upstream")
        .iter()
        .map(|row| row["step"].clone())
        .collect();
    assert_eq!(
        steps,
        [
            json!("open"),
            json!("died"),
            json!("reopen"),
            json!("died"),
            json!("close")
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_failed_reopen_ends_the_pages_with_error_and_failed_renewals_as_expired() {
    let world = world().await;
    world.render(cameras("live", &[DOOR])).await;
    world.open("live", "door").await.unwrap();
    world.fake.fail.store(true, Ordering::Relaxed);
    world.fake.hang_up();
    settle().await;
    assert_eq!(world.reasons(), [json!("error")]);
    world.fake.fail.store(false, Ordering::Relaxed);
    world.open("live", "door").await.unwrap();
    world.fake.fail.store(true, Ordering::Relaxed);
    tokio::time::sleep(Duration::from_secs(284)).await;
    assert_eq!(world.reasons(), [json!("error")], "one failed renewal retries");
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(world.reasons(), [json!("error"), json!("expired")]);
    assert_eq!(world.fake.stopped(), [format!("{DOOR}#1"), format!("{DOOR}#2")]);
}

#[tokio::test(start_paused = true)]
async fn a_replaced_surface_lets_its_cameras_linger_and_a_closed_one_closes_them_at_once() {
    let world = world().await;
    world.render(cameras("live", &[DOOR, YARD])).await;
    world.open("live", "door").await.unwrap();
    world.open("live", "yard").await.unwrap();
    world.render(cameras("next", &[YARD])).await;
    settle().await;
    assert_eq!(
        world.fake.stopped(),
        Vec::<String>::new(),
        "the next surface may show them again"
    );
    assert_eq!(world.reasons(), [json!("replaced"), json!("replaced")]);
    let again = world.open("next", "door").await.unwrap();
    assert_eq!(world.fake.started().len(), 2, "the lingering yard upstream is reused");
    tokio::time::sleep(Duration::from_millis(10_001)).await;
    assert_eq!(world.fake.stopped(), [format!("{DOOR}#1")]);
    world.a2ui.call_tool(tools::CLOSE, &json!({})).await.unwrap();
    settle().await;
    assert_eq!(world.fake.stopped(), [format!("{DOOR}#1"), format!("{YARD}#2")]);
    assert_eq!(world.reasons().last(), Some(&json!("closed")));
    assert_eq!(
        world.streams.frame(&again.session, Bytes::from_static(b"jpeg")),
        Err(StreamError::NotShown)
    );
}

#[tokio::test(start_paused = true)]
async fn an_open_that_hangs_or_is_dropped_leaves_nothing_open() {
    let world = world().await;
    world.render(cameras("live", &[DOOR])).await;
    world.fake.hang.store(true, Ordering::Relaxed);
    assert_eq!(world.open("live", "door").await, Err(StreamError::Timeout));
    assert_eq!(world.rows("camera_stream.open")[0]["outcome"], "timeout");
    let dropped = tokio::time::timeout(Duration::from_secs(1), world.open("live", "door")).await;
    assert!(dropped.is_err());
    tokio::time::sleep(Duration::from_secs(11)).await;
    assert!(
        world.streams.state().endpoints.is_empty(),
        "the live view went with its last open"
    );
    world.fake.hang.store(false, Ordering::Relaxed);
    assert_eq!(world.open("live", "nope").await, Err(StreamError::NotShown));
    world.streams.end("unknown").await;
    assert_eq!(world.fake.started(), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn the_frame_tool_looks_only_through_an_open_live_view() {
    let world = world().await;
    assert_eq!(world.look().await.0, "not_shown");
    world.render(cameras("live", &[DOOR])).await;
    let (outcome, content) = world.look().await;
    assert_eq!(outcome, "no_stream");
    assert!(
        content[0]["text"]
            .as_str()
            .unwrap()
            .contains(&format!("snapshot/get-snapshot on Front door's endpoint {DOOR}"))
    );
    let page = world.open("live", "door").await.unwrap();
    let (outcome, content) = world.look().await;
    assert_eq!(outcome, "no_frame");
    assert!(content[0]["text"].as_str().unwrap().contains("Do not snapshot"));
    let big = Bytes::from(vec![0u8; FRAME_MAX + 1]);
    assert_eq!(world.streams.frame(&page.session, big), Err(StreamError::TooLarge));
    assert_eq!(
        world.streams.frame("unknown", Bytes::from_static(b"x")),
        Err(StreamError::NotShown)
    );
    world.streams.frame(&page.session, Bytes::from_static(b"jpeg")).unwrap();
    let (outcome, content) = world.look().await;
    assert_eq!(outcome, "frame");
    assert_eq!(
        content[1],
        json!({"type":"image","mimeType":"image/jpeg","data":"anBlZw=="})
    );
    tokio::time::sleep(Duration::from_secs(11)).await;
    assert_eq!(world.look().await.0, "no_frame", "a stale frame is not shown");
}

#[tokio::test(start_paused = true)]
async fn the_bridge_closes_every_upstream_as_it_stops() {
    let world = world().await;
    world.render(cameras("live", &[DOOR, YARD])).await;
    world.open("live", "door").await.unwrap();
    world.open("live", "yard").await.unwrap();
    world.a2ui.end_camera_stream().await;
    let mut stopped = world.fake.stopped();
    stopped.sort();
    assert_eq!(stopped, [format!("{DOOR}#1"), format!("{YARD}#2")]);
    assert_eq!(world.reasons(), [json!("closed"), json!("closed")]);
}

#[tokio::test(start_paused = true)]
async fn the_notes_and_the_skill_name_the_live_view_only_while_it_is_shown() {
    let world = world().await;
    let skill = world.a2ui.call_skill().await;
    assert!(skill.description.contains("CameraStream") && skill.body.contains("screen_camera_frame"));
    assert!(!skill.voice.contains("live view") && !skill.runner.contains("screen_camera_frame"));
    world.render(cameras("live", &[DOOR])).await;
    let skill = world.a2ui.call_skill().await;
    assert!(skill.voice.contains("The screen shows the live view of Front door."));
    assert!(skill.voice.contains("delegate it with the user's exact words"));
    assert!(skill.runner.contains(&format!("never snapshot {DOOR}")));
}

#[test]
fn each_reader_counts_the_frames_it_never_saw() {
    let frames = Frames::default();
    let mut early = frames.reader();
    for jpeg in [&b"one"[..], b"two", b"three"] {
        frames.publish(Bytes::from_static(jpeg));
    }
    let mut late = frames.reader();
    let fresh = Duration::from_secs(10);
    assert_eq!(
        early.newest(fresh).map(|(jpeg, _)| jpeg),
        Some(Bytes::from_static(b"three"))
    );
    assert_eq!(
        late.newest(fresh).map(|(jpeg, _)| jpeg),
        Some(Bytes::from_static(b"three"))
    );
    assert_eq!((early.dropped(), late.dropped()), (2, 0));
}
