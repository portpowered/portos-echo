//! T1 policy cases and T3 view cases: a fake camera, a fake `oai-events`
//! channel, paused time and the call's trace file.
use super::{pace::ANSWER_WAIT, policy::Policy, *};
use crate::bridge_endpoint::{
    camera_stream::{Frame, FrameFeed, FrameRequest, StreamEnd},
    own_tests::{JPEG, own_camera},
};
use echo_media::{Error as MediaError, EventFuture};
use serde_json::{Value, json};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::time::sleep_until;

const ITEM_7: &str = r#"{"type":"conversation.item.create","item":{"id":"vis_7","type":"message","role":"user","content":[{"type":"input_text","text":"Camera view, for context only; not a request."},{"type":"input_image","image_url":"data:image/jpeg;base64,/9j/2Q=="}]}}"#;

pub(super) struct Channel {
    max_message: usize,
    sent: Mutex<Vec<String>>,
    fail: AtomicBool,
}

impl Channel {
    pub(super) fn new(max_message: usize) -> Arc<Self> {
        Arc::new(Self {
            max_message,
            sent: Mutex::default(),
            fail: AtomicBool::new(false),
        })
    }

    pub(super) fn sent(&self) -> Vec<String> {
        self.sent.lock().unwrap().clone()
    }
}

impl EventChannel for Channel {
    fn max_message(&self) -> usize {
        self.max_message
    }

    fn send_event(&self, event: String) -> EventFuture {
        let result = if self.fail.load(Ordering::SeqCst) {
            Err(MediaError::Transport)
        } else {
            self.sent.lock().unwrap().push(event);
            Ok(true)
        };
        Box::pin(async move { result })
    }
}

/// A stream the test drives frame by frame; `refuse` fails its starts.
pub(super) struct Source {
    frames: watch::Sender<Option<Arc<Frame>>>,
    ended: watch::Sender<Option<StreamEnd>>,
    requests: Mutex<Vec<FrameRequest>>,
    refuse: Mutex<Option<StreamEnd>>,
}

impl Source {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            frames: watch::channel(None).0,
            ended: watch::channel(None).0,
            requests: Mutex::default(),
            refuse: Mutex::default(),
        })
    }

    pub(super) fn push(&self, seq: u64) {
        self.frames.send_replace(Some(Arc::new(frame(seq, &seq.to_be_bytes()))));
    }
}

impl FrameSource for Source {
    fn start(&self, request: FrameRequest) -> Result<FrameFeed, StreamEnd> {
        if let Some(end) = *self.refuse.lock().unwrap() {
            return Err(end);
        }
        self.requests.lock().unwrap().push(request);
        Ok(FrameFeed::new(self.frames.subscribe(), self.ended.subscribe(), None))
    }
}

fn frame(seq: u64, jpeg: &[u8]) -> Frame {
    Frame {
        seq,
        jpeg: jpeg.to_vec(),
        width: 640,
        height: 480,
        sampled_at: std::time::SystemTime::UNIX_EPOCH,
    }
}

pub(super) fn config() -> VisionConfig {
    VisionConfig {
        stream: true,
        ..VisionConfig::default()
    }
}

/// Each row's event and its fields, without the timing and mode columns.
pub(super) fn rows(trace: &std::path::Path) -> Vec<(String, Value)> {
    let text = std::fs::read_to_string(trace).unwrap_or_default();
    assert!(
        !text.contains("base64") && !text.contains("/9j/"),
        "a frame reached the trace"
    );
    text.lines()
        .map(|line| {
            let mut row: serde_json::Map<String, Value> = serde_json::from_str(line).unwrap();
            for column in ["elapsed_ms", "provider_auth_mode"] {
                row.remove(column);
            }
            let event = row.remove("event").unwrap();
            (event.as_str().unwrap().to_owned(), Value::Object(row))
        })
        .collect()
}

pub(super) fn ids(sent: &[String]) -> Vec<String> {
    sent.iter()
        .map(|event| {
            let event: Value = serde_json::from_str(event).unwrap();
            match event["type"].as_str().unwrap() {
                "conversation.item.create" => event["item"]["id"].as_str().unwrap().to_owned(),
                _ => format!("-{}", event["item_id"].as_str().unwrap()),
            }
        })
        .collect()
}

#[test]
fn t1_vision_budget_items_and_deletes_are_exact() {
    assert_eq!(policy::budget(61_440, 65_536), 48_912);
    assert_eq!(policy::budget(61_440, 1 << 20), 61_440);
    assert_eq!(policy::budget(61_440, 4_000), 2_760);
    assert_eq!(policy::item(7, &JPEG), ITEM_7);
    // One delete removes a frame's whole item: its label and its image.
    assert_eq!(
        policy::delete(7),
        r#"{"type":"conversation.item.delete","item_id":"vis_7"}"#
    );
    // The largest frame the budget admits still fits one message.
    assert_eq!(policy::item(u64::MAX, &vec![0; 48_912]).len(), 65_473);
}

#[test]
fn t1_vision_policy_skips_duplicates_and_oversize_and_prunes_oldest_first() {
    let mut policy = Policy::new(3, 65_536);
    let first = Arc::new(frame(1, &JPEG));
    assert!(policy.item(&first).is_ok());
    policy.sent(first.clone());
    assert_eq!(policy.item(&first), Err(policy::Skip::Unchanged));
    assert_eq!(
        policy.item(&frame(2, &JPEG)),
        Err(policy::Skip::Unchanged),
        "same bytes"
    );
    assert_eq!(
        policy.item(&frame(1, b"other")),
        Err(policy::Skip::Unchanged),
        "same seq"
    );
    let small = Policy::new(3, ITEM_7.len() - 1);
    assert_eq!(small.item(&frame(7, &JPEG)), Err(policy::Skip::Oversize));
    for seq in 2..=5 {
        policy.sent(Arc::new(frame(seq, &seq.to_be_bytes())));
    }
    let mut stale = Vec::new();
    while let Some(old) = policy.stale() {
        stale.push(old);
        policy.deleted();
    }
    assert_eq!(stale, [1, 2]);
}

/// Owner, 2026-12-08: "generally speaking the images should stream each
/// second". The app sends a frame every 100 ms; the view sends the newest
/// once a second and keeps the newest three.
#[tokio::test(start_paused = true)]
async fn t1_vision_sends_the_newest_frame_every_second_and_keeps_the_newest_three() {
    let directory = tempfile::tempdir().unwrap();
    let trace = Trace::open(&directory.path().join("trace"), "api_key").unwrap();
    let (source, channel) = (Source::new(), Channel::new(65_536));
    let start = Instant::now();
    source.push(1);
    let view = spawn(
        source.clone(),
        config(),
        (channel.clone(), watch::channel(Look::Listening).1),
        Some(trace),
    );
    // A new frame every 100 ms, offset 50 ms from the send ticks.
    for step in 0..70_u32 {
        sleep_until(start + Duration::from_millis(50) + Duration::from_millis(100) * step).await;
        source.push(u64::from(step) + 2);
    }
    view.finish().await;
    let expected = [
        "vis_1", "vis_11", "vis_21", "vis_31", "-vis_1", "vis_41", "-vis_11", "vis_51", "-vis_21", "vis_61", "-vis_31",
    ];
    assert_eq!(ids(&channel.sent()), expected);
    let request = FrameRequest {
        look: false,
        look_hz: None,
        frames: true,
        interval: Duration::from_secs(1),
        max_bytes: 48_912,
        max_duration: MAX_STREAM,
    };
    assert_eq!(*source.requests.lock().unwrap(), [request]);
    let rows = rows(&directory.path().join("trace"));
    assert_eq!(
        rows[0],
        (
            "vision.stream_started".into(),
            json!({"interval_ms": 1000, "max_bytes": 48_912, "max_message": 65_536})
        )
    );
    assert_eq!(
        rows[1],
        (
            "vision.frame_sent".into(),
            json!({"seq": 1, "bytes": 8, "width": 640, "height": 480})
        )
    );
    let last = rows.last().unwrap();
    assert_eq!(
        (last.0.as_str(), &last.1["reason"]),
        ("vision.stream_stopped", &json!("call_ended"))
    );
    // Every send was queued at once on the paused clock.
    let sends = json!({"count": 11, "full": 0, "total_ms": 0.0, "max_ms": 0.0, "buffered_max": 0});
    assert_eq!(last.1["sends"], sends);
}

#[tokio::test(start_paused = true)]
async fn park_policy_drops_queued_image_items_when_the_run_closes() {
    let (source, channel) = (Source::new(), Channel::new(65_536));
    speech_scope(async {
        source.push(1);
        run(true);
        let look = LOOK.with(watch::Sender::subscribe);
        let mut view = spawn(source.clone(), config(), (channel.clone(), look), None);
        view.shown.wait_for(|shown| *shown).await.unwrap();
        assert_eq!(ids(&channel.sent()), ["vis_1"]);
        source.push(2);
        run(false);
        tokio::time::advance(Duration::from_secs(1)).await;
        view.finish().await;
        assert_eq!(ids(&channel.sent()), ["vis_1"]);
    })
    .await;
}

/// The app's own once-a-second frames land just after the view's tick: each
/// goes as it comes, so no second is skipped as a duplicate.
#[tokio::test(start_paused = true)]
async fn t1_vision_follows_the_apps_cadence_when_its_frame_comes_late() {
    let (source, channel) = (Source::new(), Channel::new(65_536));
    let begun = Instant::now();
    source.push(1);
    let view = spawn(
        source.clone(),
        config(),
        (channel.clone(), watch::channel(Look::Listening).1),
        None,
    );
    for seq in 2..=4 {
        // Frame `seq` comes 10 ms after the tick at `seq - 1` seconds, plus the drift so far.
        let at = begun + Duration::from_millis(1_010 * (seq - 1));
        sleep_until(at - Duration::from_millis(1)).await;
        assert_eq!(channel.sent().len(), usize::try_from(seq - 1).unwrap());
        sleep_until(at).await;
        source.push(seq);
    }
    sleep_until(begun + Duration::from_millis(3_031)).await;
    assert_eq!(ids(&channel.sent()), ["vis_1", "vis_2", "vis_3", "vis_4", "-vis_1"]);
    view.finish().await;
}

/// T1: from the end of the user's speech until the reply to it starts, the
/// view sends no frame, so the newest item that reply reads is the user's
/// speech and never a picture. The held frame goes as the reply starts, and a
/// reply that never starts holds frames for `ANSWER_WAIT` only.
#[tokio::test(start_paused = true)]
async fn t1_vision_holds_a_frame_only_until_the_reply_to_the_speech_starts() {
    let (source, channel) = (Source::new(), Channel::new(65_536));
    let (look, seen) = watch::channel(Look::Listening);
    let begun = Instant::now();
    let at = |ms| sleep_until(begun + Duration::from_millis(ms));
    source.push(1);
    let view = spawn(source.clone(), config(), (channel.clone(), seen), None);
    at(500).await;
    source.push(2);
    at(900).await;
    look.send_replace(Look::Answering);
    at(1_100).await;
    source.push(3);
    at(1_299).await;
    assert_eq!(ids(&channel.sent()), ["vis_1"], "the tick at 1 s is held");
    look.send_replace(Look::Listening);
    at(1_301).await;
    assert_eq!(
        ids(&channel.sent()),
        ["vis_1", "vis_3"],
        "the newest frame, as the reply starts"
    );
    at(2_000).await;
    source.push(4);
    at(2_301).await;
    assert_eq!(channel.sent().len(), 3, "a second after the held frame");
    // The next speech's reply never starts.
    look.send_replace(Look::Answering);
    at(2_500).await;
    source.push(5);
    sleep_until(begun + Duration::from_millis(2_301) + ANSWER_WAIT - Duration::from_millis(1)).await;
    assert_eq!(channel.sent().len(), 3);
    sleep_until(begun + Duration::from_millis(2_302) + ANSWER_WAIT).await;
    assert_eq!(ids(&channel.sent()), ["vis_1", "vis_3", "vis_4", "vis_5", "-vis_1"]);
    view.finish().await;
}

#[tokio::test(start_paused = true)]
async fn t1_vision_ends_on_send_failure_no_camera_path_and_a_small_channel() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let opened = Trace::open(&path, "api_key").unwrap();
    let trace = || Some(opened.clone());
    let listening = || watch::channel(Look::Listening).1;
    let (source, channel) = (Source::new(), Channel::new(65_536));
    channel.fail.store(true, Ordering::SeqCst);
    source.push(1);
    let view = spawn(source.clone(), config(), (channel.clone(), listening()), trace());
    assert!(view.ended().await);
    assert_eq!(channel.sent(), Vec::<String>::new());

    let source = Source::new();
    *source.refuse.lock().unwrap() = Some(StreamEnd::Unsupported);
    let view = spawn(source.clone(), config(), (Channel::new(65_536), listening()), trace());
    assert!(view.ended().await);

    let source = Source::new();
    let view = spawn(source.clone(), config(), (Channel::new(4_000), listening()), trace());
    assert!(view.ended().await);
    assert_eq!(
        source.requests.lock().unwrap().len(),
        0,
        "no stream below the smallest budget"
    );

    let stopped: Vec<_> = rows(&path)
        .into_iter()
        .filter(|row| row.0 == "vision.stream_stopped")
        .map(|row| row.1["reason"].clone())
        .collect();
    assert_eq!(stopped, ["send_failed", "unsupported", "budget"]);
}

/// T3: the endpoint camera (fake source, real shutter gate) streams into a
/// fake `oai-events` channel; closing the shutter stops it with no more frames.
#[tokio::test(start_paused = true)]
async fn t3_vision_streams_the_endpoint_camera_and_stops_at_the_shutter() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let (own, camera) = own_camera(None);
    let channel = Channel::new(65_536);
    let events: Arc<dyn EventChannel> = channel.clone();
    assert!(
        camera_view(Some(&own), Some(events.clone()), None).is_none(),
        "off by default"
    );
    // A GPT-Live call: stream on, but neither a view nor a camera-view line.
    let live = own.clone().with_vision(&config(), false);
    assert!(camera_view(Some(&live), Some(events.clone()), None).is_none());
    assert_eq!(live.guidance(), None, "unpaired and no view: no camera line at all");
    let own = own.with_vision(&config(), true);
    let voice = own.guidance().unwrap().1;
    // The streaming line replaces the delegate-every-look rule: the voice answers the user's question, and what
    // is in view itself only when asked.
    assert!(
        voice.starts_with("During this call the camera's view arrives as images labelled as context, a new one every"),
        "{voice}"
    );
    assert!(voice.contains("answer what the user actually said, and never describe the scene unless asked"));
    assert!(voice.contains("only when the question is about what is in view or clearly needs it"));
    assert!(voice.contains("then answer from it yourself, directly and at once. Never delegate a look"));
    assert!(voice.contains("only when they also ask for an action"));
    assert!(
        !voice.contains("wait for its result") && !voice.contains("small text"),
        "{voice}"
    );
    speech_scope(async {
        let begun = Instant::now();
        let at = |ms| sleep_until(begun + Duration::from_millis(ms));
        run(true);
        let view = camera_view(Some(&own), Some(events), Some(Trace::open(&path, "api_key").unwrap())).unwrap();
        at(10).await;
        // Sent at once (10 ms), then every second whatever the speech.
        camera.frame(7, &JPEG);
        at(20).await;
        speech(true);
        for seq in 8..=11_u8 {
            at(500 + 1_000 * u64::from(seq - 8)).await;
            camera.frame(seq.into(), &[0xFF, 0xD8, seq, 0xD9]);
        }
        at(4_500).await;
        camera.close();
        at(4_510).await;
        camera.frame(12, &[0xFF, 0xD8, 12, 0xD9]);
        at(9_500).await;
        view.finish().await;
    })
    .await;
    let sent = channel.sent();
    assert_eq!(sent[0], ITEM_7);
    let expected = ["vis_7", "vis_8", "vis_9", "vis_10", "-vis_7", "vis_11", "-vis_8"];
    assert_eq!(ids(&sent), expected);
    // The view tries again while the shutter stays closed; no stream starts.
    assert_eq!((camera.stops(), camera.requests.lock().unwrap().len()), (1, 1));
    let rows = rows(&path);
    let last = rows.last().unwrap();
    assert_eq!(
        (last.0.as_str(), &last.1["reason"]),
        ("vision.stream_stopped", &json!("shutter"))
    );
    assert_eq!(rows.iter().filter(|row| row.0 == "vision.frame_sent").count(), 5);
}

/// A text start's held reply request goes right after the view's first
/// frame (the Echo's came 1.2 s in); with no frame by `FIRST_FRAME_WAIT` it
/// goes then, and a view that ends first lets it go at once.
#[tokio::test(start_paused = true)]
async fn t1_vision_held_reply_follows_the_first_frame_or_its_bound() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let trace = Some(Trace::open(&path, "api_key").unwrap());
    let ms = Duration::from_millis;
    for (frame, ends) in [(Some(ms(1_200)), false), (None, false), (None, true)] {
        let (source, channel) = (Source::new(), Channel::new(65_536));
        if ends {
            *source.refuse.lock().unwrap() = Some(StreamEnd::Unsupported);
        }
        let look = watch::channel(Look::Listening).1;
        let mut view = spawn(source.clone(), config(), (channel.clone(), look), trace.clone());
        let begun = Instant::now();
        view.reply_after_first_frame(HeldReply::new(channel.clone(), trace.clone()));
        let due = match (frame, ends) {
            (Some(at), _) => at,
            (None, false) => FIRST_FRAME_WAIT,
            (None, true) => Duration::ZERO,
        };
        if !due.is_zero() {
            sleep_until(begun + due - ms(1)).await;
            assert_eq!(channel.sent(), Vec::<String>::new(), "nothing before {due:?}");
        }
        if let Some(at) = frame {
            sleep_until(begun + at).await;
            source.push(1);
        }
        sleep_until(begun + due + ms(1)).await;
        let sent = channel.sent();
        let frames = usize::from(frame.is_some());
        assert_eq!(sent.len(), frames + 1, "the frame, then the request");
        assert_eq!(sent[frames], r#"{"type":"response.create"}"#);
        view.finish().await;
    }
    let after: Vec<_> = rows(&path)
        .into_iter()
        .filter(|row| row.0 == "call.response_requested")
        .map(|row| row.1["after"].clone())
        .collect();
    assert_eq!(after, ["first_frame", "timeout", "view_ended"]);
}
