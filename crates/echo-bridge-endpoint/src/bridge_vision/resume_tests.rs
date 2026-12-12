//! T3: the view streams in each run of a call, and a camera end does not end
//! it (owner, 2026-12-08). On the Echo the screen app's camera session
//! detached mid-run and reattached; the view stopped as `camera_unavailable`
//! for the rest of the call, and the call's next run started no stream at
//! all. The endpoint camera (fake app, real feed) streams into a fake
//! `oai-events` channel on paused time.
use super::{
    vision_tests::{Channel, config, ids, rows},
    *,
};
use crate::bridge_endpoint::own_tests::{JPEG, own_camera};
use serde_json::{Value, json};
use tokio::time::sleep_until;

/// Each row's event and, for a stop, its reason; frames left out.
fn stream_rows(path: &std::path::Path) -> Vec<(String, Value)> {
    rows(path)
        .into_iter()
        .filter(|row| row.0 != "vision.frame_sent")
        .map(|(event, fields)| match event.as_str() {
            "vision.stream_stopped" => (event, fields["reason"].clone()),
            "vision.stream_resumed" => (event, fields),
            _ => (event, Value::Null),
        })
        .collect()
}

/// The session detaches mid-run: the view waits with a doubling backoff
/// (250 ms, 500 ms, 1 s) while the app is away, starts the stream again once
/// it is back, and the frames go on with new item ids.
#[tokio::test(start_paused = true)]
async fn t3_vision_resumes_the_stream_after_the_camera_session_reattaches() {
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
        run(true);
        let view = camera_view(Some(&own), Some(events), Some(Trace::open(&path, "api_key").unwrap())).unwrap();
        at(10).await;
        camera.frame(1, &[0xFF, 0xD8, 1, 0xD9]);
        at(500).await;
        camera.attach(false);
        at(1_400).await;
        assert_eq!(requests(), 1, "no stream while the app is away");
        camera.attach(true);
        at(2_249).await;
        assert_eq!(requests(), 1, "the third retry is due at 2.25 s");
        at(2_251).await;
        assert_eq!(requests(), 2);
        camera.frame(1, &[0xFF, 0xD8, 2, 0xD9]);
        at(3_000).await;
        camera.frame(2, &[0xFF, 0xD8, 3, 0xD9]);
        at(3_400).await;
        view.finish().await;
    })
    .await;
    assert_eq!(ids(&channel.sent()), ["vis_1", "vis_3", "vis_4"]);
    let stopped = |reason: &str| ("vision.stream_stopped".to_owned(), json!(reason));
    let resumed = (
        "vision.stream_resumed".to_owned(),
        json!({"after": "camera_unavailable", "attempts": 3, "waited_ms": 1_750}),
    );
    let started = ("vision.stream_started".to_owned(), Value::Null);
    assert_eq!(
        stream_rows(&path),
        [started, stopped("camera_unavailable"), resumed, stopped("call_ended")]
    );
}

/// A run whose stream died ends while the view waits to retry: the call's
/// next run starts a fresh stream, as a run's first. A call that ends while
/// the view waits stops it with no more starts and no more rows.
#[tokio::test(start_paused = true)]
async fn t3_vision_streams_in_a_later_run_and_stops_when_the_call_ends_in_a_wait() {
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
        run(true);
        let view = camera_view(Some(&own), Some(events), Some(Trace::open(&path, "api_key").unwrap())).unwrap();
        at(10).await;
        camera.frame(1, &[0xFF, 0xD8, 1, 0xD9]);
        at(500).await;
        camera.attach(false);
        at(600).await;
        run(false);
        camera.attach(true);
        at(65_000).await;
        assert_eq!(requests(), 1, "no start between runs");
        run(true);
        at(65_010).await;
        assert_eq!(requests(), 2, "the next run streams at once");
        camera.frame(1, &[0xFF, 0xD8, 2, 0xD9]);
        at(65_500).await;
        camera.attach(false);
        at(65_600).await;
        view.finish().await;
        assert_eq!(requests(), 2, "the call ended in the wait: no start after it");
    })
    .await;
    assert_eq!(ids(&channel.sent()), ["vis_1", "vis_3"]);
    let stopped = |reason: &str| ("vision.stream_stopped".to_owned(), json!(reason));
    let started = ("vision.stream_started".to_owned(), Value::Null);
    assert_eq!(
        stream_rows(&path),
        [
            started.clone(),
            stopped("camera_unavailable"),
            started,
            stopped("camera_unavailable")
        ]
    );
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
