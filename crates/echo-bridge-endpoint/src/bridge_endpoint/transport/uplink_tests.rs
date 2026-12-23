//! T1: a snapshot's upload has its own budget after the capture, to the reply
//! deadline less `TIMEOUT_RESERVE`, and each delivery outcome answers once:
//! the image, or `TIMEOUT` at once, never after the reply deadline. Paused
//! clock; a scripted uplink keeps `Outbox`'s contract (it expires at its
//! deadline).
use super::*;
use crate::bridge_camera::{Board, MediaFence};
use portos_device::REPLY_WINDOW;
use serde_json::{Value, json};
use std::{collections::VecDeque, sync::Mutex};
use tokio::time::{advance, sleep, sleep_until};

/// The cronos capture of 2026-12-23: its still was ready 3.2 s after the command.
const CAPTURED: Duration = Duration::from_millis(3200);
const IMAGE: &[u8] = b"{\"snapshot\":\"synthetic\"}";

/// One delivery: answered with `Delivery` after a delay, unless its deadline comes first.
struct Scripted {
    steps: Mutex<VecDeque<(Duration, Delivery)>>,
    sent: Mutex<Vec<(Vec<u8>, Instant, Instant)>>,
}

impl Scripted {
    fn new(steps: &[(Duration, Delivery)]) -> Self {
        Self {
            steps: Mutex::new(steps.iter().copied().collect()),
            sent: Mutex::default(),
        }
    }

    /// Each message's body, when it was posted and its deadline.
    fn sent(&self) -> Vec<(Vec<u8>, Instant, Instant)> {
        self.sent.lock().unwrap().clone()
    }
}

impl Uplink for Scripted {
    async fn deliver(&self, body: Option<Vec<u8>>, deadline: Instant) -> Delivery {
        let (delay, delivery) = self.steps.lock().unwrap().pop_front().unwrap();
        self.sent
            .lock()
            .unwrap()
            .push((body.unwrap(), Instant::now(), deadline));
        tokio::select! {
            biased;
            () = sleep_until(deadline) => Delivery::Expired,
            () = sleep(delay) => delivery,
        }
    }
}

struct Run {
    sent: Vec<(Vec<u8>, Instant, Instant)>,
    received: Instant,
    rows: Vec<Value>,
}

/// A snapshot captured at `CAPTURED` after its command, sent through `steps`.
async fn run(steps: &[(Duration, Delivery)]) -> Run {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("trace");
    let trace = Trace::open(&path, "api_key").unwrap();
    let received = Instant::now();
    advance(CAPTURED).await;
    let uplink = Scripted::new(steps);
    let snapshot = Snapshot {
        body: Some(IMAGE.to_vec()),
        timeout: Some(b"TIMEOUT".to_vec()),
        busy: Some(b"CAMERA_BUSY".to_vec()),
        fence: MediaFence::new(None).unwrap(),
        received,
    };
    send_snapshot(&uplink, Some(&trace), snapshot, received + REPLY_WINDOW).await;
    let rows = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == "endpoint.snapshot_reply" || row["event"] == "endpoint.command")
        .map(|mut row| {
            let row = row.as_object_mut().unwrap();
            row.remove("elapsed_ms");
            row.remove("provider_auth_mode");
            Value::Object(std::mem::take(row))
        })
        .collect();
    Run {
        sent: uplink.sent(),
        received,
        rows,
    }
}

/// The delivery row and the audit row, in that order.
fn rows(outcome: &str, http_status: Option<u16>, upload_ms: u64, code: &str, duration_ms: u64) -> Vec<Value> {
    vec![
        json!({"event": "endpoint.snapshot_reply", "outcome": outcome, "http_status": http_status,
            "body_bytes": IMAGE.len(), "upload_ms": upload_ms, "budget_ms": 4800}),
        json!({"event": "endpoint.command", "name": "get-snapshot", "code": code, "duration_ms": duration_ms}),
    ]
}

#[tokio::test(start_paused = true)]
async fn a_slow_upload_after_a_late_capture_answers_the_image_past_the_capture_window() {
    let run = run(&[(Duration::from_secs(4), Delivery::Answered)]).await;
    let upload_by = run.received + REPLY_WINDOW - TIMEOUT_RESERVE;
    assert_eq!(run.sent, [(IMAGE.to_vec(), run.received + CAPTURED, upload_by)]);
    let window = Board::of("cronos").capture_window;
    assert!(run.received + CAPTURED + Duration::from_secs(4) > run.received + window);
    assert_eq!(run.rows, rows("answered", None, 4000, "OK", 7200));
}

#[tokio::test(start_paused = true)]
async fn an_upload_that_never_finishes_answers_timeout_before_the_reply_deadline() {
    let never = Duration::from_secs(3600);
    let run = run(&[(never, Delivery::Answered), (Duration::ZERO, Delivery::Answered)]).await;
    let deadline = run.received + REPLY_WINDOW;
    let upload_by = deadline - TIMEOUT_RESERVE;
    assert_eq!(
        run.sent,
        [
            (IMAGE.to_vec(), run.received + CAPTURED, upload_by),
            (b"TIMEOUT".to_vec(), upload_by, deadline),
        ]
    );
    assert_eq!(run.rows, rows("expired", None, 4800, "TIMEOUT", 8000));
}

#[tokio::test(start_paused = true)]
async fn a_refused_upload_answers_timeout_at_once_and_an_unrouted_one_nothing() {
    let refused = run(&[
        (Duration::from_millis(300), Delivery::Refused { status: 413 }),
        (Duration::ZERO, Delivery::Answered),
    ])
    .await;
    let at = refused.received + CAPTURED + Duration::from_millis(300);
    assert_eq!(
        refused.sent[1],
        (b"TIMEOUT".to_vec(), at, refused.received + REPLY_WINDOW)
    );
    assert_eq!(refused.rows, rows("refused", Some(413), 300, "TIMEOUT", 3500));
    let unrouted = run(&[(Duration::from_millis(300), Delivery::Unrouted)]).await;
    assert_eq!(unrouted.sent.len(), 1);
    assert_eq!(unrouted.rows, rows("unrouted", Some(404), 300, "OK", 3500));
}
