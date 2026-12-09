//! T1 policy cases and T3 view cases: a fake camera, a fake `oai-events`
//! channel, paused time and the call's trace file.
use super::*;
use crate::bridge_endpoint::{
    camera_stream::StreamEnd,
    own_tests::{JPEG, own_camera},
};
use echo_media::EventFuture;
use serde_json::Value;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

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

/// A stream the test drives frame by frame.
pub(super) struct Source {
    frames: watch::Sender<Option<Arc<Frame>>>,
    ended: watch::Sender<Option<StreamEnd>>,
    requests: Mutex<Vec<FrameRequest>>,
}

impl Source {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            frames: watch::channel(None).0,
            ended: watch::channel(None).0,
            requests: Mutex::default(),
        })
    }

    pub(super) fn push(&self, seq: u64) {
        self.frames.send_replace(Some(Arc::new(frame(seq, &seq.to_be_bytes()))));
    }
}

impl FrameSource for Source {
    fn start(&self, request: FrameRequest) -> Result<FrameFeed, StreamEnd> {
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
fn rows(trace: &std::path::Path) -> Vec<(String, Value)> {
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

fn ids(sent: &[String]) -> Vec<String> {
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
    assert!(!policy.started());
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

#[tokio::test(start_paused = true)]
async fn t1_vision_follows_speech_rates_and_keeps_the_newest_three() {
    let directory = tempfile::tempdir().unwrap();
    let trace = Trace::open(&directory.path().join("trace"), "api_key").unwrap();
    let (source, channel) = (Source::new(), Channel::new(65_536));
    let (speech, heard) = watch::channel(Look::Listening);
    let start = Instant::now();
    source.push(1);
    let view = spawn(source.clone(), config(), (channel.clone(), heard), Some(trace));
    // A new frame every 100 ms, offset 50 ms from the send ticks.
    for step in 0..160_u32 {
        let at = start + Duration::from_millis(50) + Duration::from_millis(100) * step;
        if step == 100 || step == 145 {
            sleep_until(at - Duration::from_millis(50)).await;
            speech.send_replace(if step == 100 { Look::Speaking } else { Look::Listening });
        }
        sleep_until(at).await;
        source.push(u64::from(step) + 2);
    }
    view.finish().await;
    // Idle every 3.03 s from 0; speaking every second from 11 s; idle again after 15 s.
    let expected = [
        "vis_1", "vis_31", "vis_62", "vis_92", "-vis_1", "vis_111", "-vis_31", "vis_121", "-vis_62", "vis_131",
        "-vis_92", "vis_141", "-vis_111", "vis_151", "-vis_121",
    ];
    assert_eq!(ids(&channel.sent()), expected);
    let requests = source.requests.lock().unwrap().clone();
    let request = FrameRequest {
        interval: Duration::from_secs(1),
        max_bytes: 48_912,
        max_duration: MAX_STREAM,
    };
    assert_eq!(requests, [request]);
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
    let pruned: Vec<_> = rows
        .iter()
        .filter(|row| row.0 == "vision.frame_pruned")
        .map(|row| row.1["seq"].clone())
        .collect();
    assert_eq!(pruned, [1, 31, 62, 92, 111, 121]);
    let last = rows.last().unwrap();
    assert_eq!(
        (last.0.as_str(), &last.1["reason"]),
        ("vision.stream_stopped", &json!("call_ended"))
    );
    // Every send was queued at once on the paused clock.
    let sends = json!({"count": 15, "full": 0, "total_ms": 0.0, "max_ms": 0.0, "buffered_max": 0});
    assert_eq!(last.1["sends"], sends);
}

/// T1: from the end of the user's speech until the reply to it is done, the
/// view sends no frame, so the newest item that reply reads is the user's
/// speech and never a picture. A frame sent while the user spoke stays, the
/// reply's end sends a fresh frame at once, and a reply whose end never comes
/// holds frames for `ANSWER_WAIT` only.
#[tokio::test(start_paused = true)]
async fn t1_vision_sends_no_frame_between_the_speech_end_and_its_reply() {
    let (source, channel) = (Source::new(), Channel::new(65_536));
    let (look, seen) = watch::channel(Look::Speaking);
    let begun = Instant::now();
    let at = |ms| sleep_until(begun + Duration::from_millis(ms));
    source.push(1);
    let view = spawn(source.clone(), config(), (channel.clone(), seen), None);
    at(500).await;
    source.push(2);
    at(1_200).await;
    assert_eq!(ids(&channel.sent()), ["vis_1", "vis_2"], "sent while the user spoke");
    // The speech is committed; frame ticks at 2 s and 3 s come before the reply is done.
    look.send_replace(Look::Answering);
    at(1_300).await;
    source.push(3);
    at(4_400).await;
    assert_eq!(ids(&channel.sent()), ["vis_1", "vis_2"]);
    look.send_replace(Look::Listening);
    at(4_401).await;
    assert_eq!(ids(&channel.sent()), ["vis_1", "vis_2", "vis_3"]);
    // The next speech's reply never ends.
    look.send_replace(Look::Answering);
    source.push(4);
    sleep_until(begun + Duration::from_millis(4_401) + ANSWER_WAIT - Duration::from_millis(1)).await;
    assert_eq!(channel.sent().len(), 3);
    sleep_until(begun + Duration::from_millis(4_402) + ANSWER_WAIT).await;
    assert_eq!(ids(&channel.sent()), ["vis_1", "vis_2", "vis_3", "vis_4", "-vis_1"]);
    view.finish().await;
}

#[tokio::test(start_paused = true)]
async fn t1_vision_stops_on_send_failure_stream_end_and_a_small_channel() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let opened = Trace::open(&path, "api_key").unwrap();
    let trace = || Some(opened.clone());
    let (source, channel) = (Source::new(), Channel::new(65_536));
    channel.fail.store(true, Ordering::SeqCst);
    source.push(1);
    let view = spawn(
        source.clone(),
        config(),
        (channel.clone(), watch::channel(Look::Listening).1),
        trace(),
    );
    assert!(view.ended().await);
    assert_eq!(channel.sent(), Vec::<String>::new());

    let source = Source::new();
    let view = spawn(
        source.clone(),
        config(),
        (Channel::new(65_536), watch::channel(Look::Listening).1),
        trace(),
    );
    source.ended.send_replace(Some(StreamEnd::Shuttered));
    assert!(view.ended().await);

    let source = Source::new();
    let view = spawn(
        source.clone(),
        config(),
        (Channel::new(4_000), watch::channel(Look::Listening).1),
        trace(),
    );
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
    assert_eq!(stopped, ["send_failed", "shutter", "budget"]);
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
        voice.starts_with("During this call the camera's view arrives as images labelled as context."),
        "{voice}"
    );
    assert!(voice.contains("answer what the user actually said, and never describe the scene unless asked"));
    assert!(voice.contains("only when the question is about what is in view or clearly needs it"));
    assert!(voice.contains("then answer from it directly and at once; do not delegate it"));
    assert!(voice.contains("only for fine detail the image cannot show clearly, such as reading small text"));
    assert!(!voice.contains("wait for its result"), "{voice}");
    speech_scope(async {
        let begun = Instant::now();
        let at = |ms| sleep_until(begun + Duration::from_millis(ms));
        run(true);
        let view = camera_view(Some(&own), Some(events), Some(Trace::open(&path, "api_key").unwrap())).unwrap();
        at(10).await;
        // Sent at once (10 ms); speech moves the next send to 1020 ms, then every second.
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
    assert_eq!(camera.stops(), 1, "the shutter stopped the app's stream");
    let rows = rows(&path);
    let last = rows.last().unwrap();
    assert_eq!(
        (last.0.as_str(), &last.1["reason"]),
        ("vision.stream_stopped", &json!("shutter"))
    );
    assert_eq!(rows.iter().filter(|row| row.0 == "vision.frame_sent").count(), 5);
}

/// T3: the endpoint camera streams into a call only while one of its runs is
/// open. A call waiting between wakes keeps no camera on: the run's end stops
/// the app's stream with no frame after it, even mid-speech. The next run
/// starts a new stream whose items never reuse an id, and the call's end
/// between runs writes nothing more.
#[tokio::test(start_paused = true)]
async fn t3_vision_streams_only_while_a_run_is_open() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let (own, camera) = own_camera(None);
    let own = own.with_vision(&config(), true);
    let channel = Channel::new(65_536);
    let events: Arc<dyn EventChannel> = channel.clone();
    let requests = || camera.requests.lock().unwrap().len();
    speech_scope(async {
        let begun = Instant::now();
        let at = |ms| sleep_until(begun + Duration::from_millis(ms));
        let view = camera_view(Some(&own), Some(events), Some(Trace::open(&path, "api_key").unwrap())).unwrap();
        speech(true);
        at(5_000).await;
        assert_eq!(requests(), 0, "no run yet: no stream");
        run(true);
        at(5_010).await;
        camera.frame(1, &JPEG);
        at(5_020).await;
        speech(true);
        camera.frame(2, &[0xFF, 0xD8, 2, 0xD9]);
        at(6_100).await;
        run(false);
        at(6_110).await;
        camera.frame(3, &[0xFF, 0xD8, 3, 0xD9]);
        at(70_000).await;
        assert_eq!((requests(), camera.stops()), (1, 1), "the run's end stopped the stream");
        run(true);
        at(70_010).await;
        // The new stream counts from 1 again.
        camera.frame(1, &[0xFF, 0xD8, 4, 0xD9]);
        at(70_020).await;
        run(false);
        at(70_030).await;
        view.finish().await;
    })
    .await;
    assert_eq!(ids(&channel.sent()), ["vis_1", "vis_2", "vis_4"]);
    assert_eq!(camera.stops(), 2);
    let rows: Vec<_> = rows(&path)
        .into_iter()
        .filter(|row| row.0 != "vision.frame_sent")
        .map(|row| (row.0, row.1["reason"].clone()))
        .collect();
    let stopped = |reason: &str| ("vision.stream_stopped".to_owned(), json!(reason));
    let started = ("vision.stream_started".to_owned(), Value::Null);
    assert_eq!(
        rows,
        [started.clone(), stopped("run_ended"), started, stopped("run_ended")]
    );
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
        let look = watch::channel(Look::Listening).1;
        let mut view = spawn(source.clone(), config(), (channel.clone(), look), trace.clone());
        let begun = Instant::now();
        view.reply_after_first_frame(HeldReply::new(channel.clone(), trace.clone()));
        if ends {
            source.ended.send_replace(Some(StreamEnd::Shuttered));
        }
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
