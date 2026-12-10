//! T1: the real camera adapter and bus with in-memory camera observations.
use super::*;
use crate::bridge_endpoint::{
    own_tests::{COMPACT, FRAME, FULL, JPEG, own_camera},
    snapshot::{
        Camera, CameraSource, CaptureError, CaptureFuture, Shutter,
        stream::{RawStream, push_frame},
    },
};
use crate::bridge_vision::{camera_view, run, speech_scope};
use echo_media::{EventChannel, EventFuture};
use serde_json::{Value, json};
use std::io::{Write, stdout};

const SLOW: Duration = Duration::from_secs(1);
const FAST: Duration = Duration::from_millis(100);
const FRESH: Duration = Duration::from_secs(2);
const REQUEST: FrameRequest = FrameRequest {
    interval: SLOW,
    max_bytes: 48_912,
    max_duration: Duration::from_secs(3_600),
    look: false,
    look_hz: None,
    frames: true,
};

struct FakeCamera {
    shutter: watch::Sender<Shutter>,
    upstream: Arc<Mutex<Upstream>>,
}

#[derive(Default)]
struct Upstream {
    requests: Vec<FrameRequest>,
    running: BTreeMap<usize, Stream>,
    stops: usize,
    peak: usize,
}

struct Stream {
    frames: watch::Sender<FrameUpdate>,
    ended: watch::Sender<Option<CaptureError>>,
}

struct Guard(Arc<Mutex<Upstream>>, usize);

impl Drop for Guard {
    fn drop(&mut self) {
        let mut upstream = self.0.lock().unwrap();
        upstream.running.remove(&self.1);
        upstream.stops += 1;
    }
}

impl CameraSource for FakeCamera {
    fn shutter(&self) -> watch::Receiver<Shutter> {
        self.shutter.subscribe()
    }

    fn shutter_now(&self) -> Shutter {
        *self.shutter.borrow()
    }

    fn capture(&self, _deadline: Instant) -> CaptureFuture<'_> {
        Box::pin(async { Err(CaptureError::Camera) })
    }

    fn stream(&self, request: FrameRequest) -> Result<RawStream, CaptureError> {
        let (frames, frames_rx) = watch::channel((0, None));
        let (ended, ended_rx) = watch::channel(None);
        let mut upstream = self.upstream.lock().unwrap();
        let id = upstream.requests.len();
        upstream.requests.push(request);
        upstream.running.insert(id, Stream { frames, ended });
        upstream.peak = upstream.peak.max(upstream.running.len());
        Ok(RawStream {
            frames: frames_rx,
            ended: ended_rx,
            guard: Box::new(Guard(self.upstream.clone(), id)),
        })
    }
}

impl FakeCamera {
    fn new() -> (Arc<Self>, FrameBus) {
        let source = Arc::new(Self {
            shutter: watch::channel(Shutter::Open).0,
            upstream: Arc::default(),
        });
        let camera = Camera {
            source: Some(source.clone()),
            ..Camera::default()
        };
        (source, FrameBus::new(Arc::new(camera), REQUEST))
    }

    fn frame(&self, seq: u64) {
        let upstream = self.upstream.lock().unwrap();
        let (_, stream) = upstream.running.last_key_value().unwrap();
        push_frame(
            &stream.frames,
            Frame {
                seq,
                jpeg: JPEG.to_vec(),
                width: 640,
                height: 480,
                sampled_at: crate::bridge_time::now(),
            },
        );
    }

    fn fail(&self) {
        let upstream = self.upstream.lock().unwrap();
        let (_, stream) = upstream.running.last_key_value().unwrap();
        stream.ended.send_replace(Some(CaptureError::Camera));
    }

    fn counts(&self) -> (usize, usize, usize) {
        let upstream = self.upstream.lock().unwrap();
        (upstream.requests.len(), upstream.stops, upstream.peak)
    }

    fn intervals_ms(&self) -> Vec<u128> {
        self.upstream
            .lock()
            .unwrap()
            .requests
            .iter()
            .map(|request| request.interval.as_millis())
            .collect()
    }
}

#[tokio::test(start_paused = true)]
async fn first_subscriber_starts_last_stops() {
    let (camera, bus) = FakeCamera::new();
    assert_eq!(camera.counts(), (0, 0, 0));
    let first = bus.subscribe(SLOW).unwrap();
    let mut second = bus.subscribe(SLOW).unwrap();
    assert_eq!(camera.counts(), (1, 0, 1));
    assert_eq!(bus.newest(FRESH), None);
    drop(first);
    assert_eq!(camera.counts(), (1, 0, 1));
    camera.frame(7);
    assert_eq!(second.recv().await.unwrap().seq, 7);
    let step = Duration::from_millis(1);
    tokio::time::advance(FRESH.checked_sub(step).unwrap()).await;
    assert_eq!(bus.newest(FRESH).unwrap().seq, 7);
    tokio::time::advance(step).await;
    assert_eq!(bus.newest(FRESH), None);
    camera.frame(8);
    assert_eq!(second.recv().await.unwrap().seq, 8);
    drop(second);
    assert_eq!(camera.counts(), (1, 1, 1));
    assert_eq!(bus.newest(FRESH), None);
    writeln!(
        stdout(),
        "starts=1 stops=1 frames=7,8 newest before/1999ms/2000ms/stopped=None/7/None/None"
    )
    .unwrap();
}

#[tokio::test(start_paused = true)]
async fn interval_is_fastest_asked_floor_200ms() {
    let (camera, bus) = FakeCamera::new();
    let mut slow = bus.subscribe(SLOW).unwrap();
    camera.frame(1);
    assert_eq!(slow.recv().await.unwrap().seq, 1);
    let mut fast = bus.subscribe(FAST).unwrap();
    camera.frame(2);
    assert_eq!(slow.recv().await.unwrap().seq, 2);
    assert_eq!(fast.recv().await.unwrap().seq, 2);
    drop(fast);
    camera.frame(3);
    assert_eq!(slow.recv().await.unwrap().seq, 3);
    assert_eq!(camera.intervals_ms(), [1_000, 200, 1_000]);
    drop(slow);
    assert_eq!(camera.counts(), (3, 3, 1));
    writeln!(
        stdout(),
        "interval_ms={:?} starts=3 stops=3 peak=1 slow=1,2,3 fast=2",
        camera.intervals_ms()
    )
    .unwrap();
}

#[tokio::test(start_paused = true)]
async fn shutter_change_ends_all() {
    let (camera, bus) = FakeCamera::new();
    for (shutter, end) in [
        (Shutter::Closed, StreamEnd::Shuttered),
        (Shutter::Unknown, StreamEnd::Camera),
    ] {
        camera.shutter.send_replace(shutter);
        assert_eq!(bus.subscribe(SLOW).err(), Some(end));
    }
    assert_eq!(camera.counts(), (0, 0, 0));

    for (transition, end) in [
        (Some(Shutter::Closed), StreamEnd::Shuttered),
        (Some(Shutter::Unknown), StreamEnd::Camera),
        (None, StreamEnd::Camera),
    ] {
        camera.shutter.send_replace(Shutter::Open);
        let mut first = bus.subscribe(SLOW).unwrap();
        let mut second = bus.subscribe(SLOW).unwrap();
        camera.frame(7);
        assert_eq!(first.recv().await.unwrap().seq, 7);
        match transition {
            Some(shutter) => {
                camera.shutter.send_replace(shutter);
                if shutter == Shutter::Closed {
                    camera.shutter.send_replace(Shutter::Open);
                }
            }
            None => camera.fail(),
        }
        assert_eq!(
            bus.newest(FRESH),
            None,
            "the cached frame is gone before the worker runs"
        );
        assert_eq!(first.recv().await, None);
        assert_eq!(second.recv().await, None, "unread pixels cannot escape");
        assert_eq!(second.end_reason(), end);
        camera.shutter.send_replace(Shutter::Open);
        let mut reopened = bus.subscribe(SLOW).unwrap();
        assert_eq!(bus.newest(FRESH), None);
        camera.frame(8);
        assert_eq!(reopened.recv().await.unwrap().seq, 8);
        assert_eq!(
            second.recv().await,
            None,
            "a fresh admission does not revive old readers"
        );
    }
    assert_eq!(camera.counts(), (6, 6, 1));
    writeln!(stdout(), "initial Closed/Unknown=Shuttered/Camera with 0 starts; close/reopen, Unknown, error end both and clear newest; reopened seq=8").unwrap();
}

#[tokio::test(start_paused = true)]
async fn stalled_subscriber_drops_counted() {
    let (camera, bus) = FakeCamera::new();
    let mut active = bus.subscribe(SLOW).unwrap();
    let mut stalled = bus.subscribe(SLOW).unwrap();
    let mut sequences = Vec::new();
    for seq in 1..=10 {
        camera.frame(seq);
        sequences.push(active.recv().await.unwrap().seq);
    }
    assert_eq!(sequences, (1..=10).collect::<Vec<_>>());
    assert_eq!(active.dropped, 0);
    assert_eq!(stalled.recv().await.unwrap().seq, 10);
    assert_eq!(stalled.dropped, 9);
    for seq in (11..=20).map(|seq| seq * 3) {
        camera.frame(seq);
    }
    assert_eq!(active.recv().await.unwrap().seq, 60);
    assert_eq!(active.dropped, 9, "nine accepted frames coalesced upstream");
    assert_eq!(stalled.recv().await.unwrap().seq, 60);
    assert_eq!(stalled.dropped, 18);
    writeln!(
        stdout(),
        "active={sequences:?} dropped=0; stalled=10 dropped=9; burst latest=60 active drops=9 stalled total=18"
    )
    .unwrap();
}

#[tokio::test(start_paused = true)]
async fn drop_baseline_survives_feed_replacement() {
    let (camera, bus) = FakeCamera::new();
    let mut slow = bus.subscribe(SLOW).unwrap();
    camera.frame(7);
    camera.frame(9);
    let mut late = bus.subscribe(SLOW).unwrap();
    assert_eq!(slow.recv().await.unwrap().seq, 9);
    assert_eq!(late.recv().await.unwrap().seq, 9);
    assert_eq!((slow.dropped, late.dropped), (1, 0));

    camera.frame(11);
    camera.frame(15);
    let mut fast = bus.subscribe(FAST).unwrap();
    camera.frame(1);
    camera.frame(3);
    assert_eq!(slow.recv().await.unwrap().seq, 3);
    assert_eq!(late.recv().await.unwrap().seq, 3);
    assert_eq!(fast.recv().await.unwrap().seq, 3);
    assert_eq!((slow.dropped, late.dropped, fast.dropped), (4, 3, 1));
    writeln!(
        stdout(),
        "late joins at seq=9 drops=0; restarted seq=3 slow/late/fast total drops=4/3/1"
    )
    .unwrap();
}

struct Events {
    sent: tokio::sync::mpsc::UnboundedSender<String>,
    hold: Mutex<Option<HoldSend>>,
}

struct HoldSend {
    started: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
    done: tokio::sync::oneshot::Sender<()>,
}

impl EventChannel for Events {
    fn max_message(&self) -> usize {
        65_536
    }

    fn send_event(&self, event: String) -> EventFuture {
        let sent = self.sent.clone();
        let hold = self.hold.lock().unwrap().take();
        Box::pin(async move {
            if let Some(hold) = hold {
                hold.started.send(()).unwrap();
                hold.release.await.unwrap();
                let queued = sent.send(event).is_ok();
                drop(hold.done);
                return Ok(queued);
            }
            Ok(sent.send(event).is_ok())
        })
    }
}

#[tokio::test(start_paused = true)]
async fn vision_uses_bus() {
    let (own, camera) = own_camera(Some(FULL));
    let config = echo_config::VisionConfig {
        stream: true,
        ..echo_config::VisionConfig::default()
    };
    let own = own.with_vision(&config, true);
    let (sender, mut sent) = tokio::sync::mpsc::unbounded_channel();
    let events = Arc::new(Events {
        sent: sender,
        hold: Mutex::default(),
    });
    speech_scope(async {
        run(true);
        let view = camera_view(Some(&own), Some(events.clone()), None).unwrap();
        let bus = FrameBus::new(own.vision().unwrap().0, REQUEST);
        let mut second = bus.subscribe(SLOW).unwrap();
        camera.frame(7, &JPEG);
        assert_eq!(second.recv().await.unwrap().seq, 7);
        let event: Value = serde_json::from_str(&sent.recv().await.unwrap()).unwrap();
        assert_eq!(event["item"]["id"], "vis_7");
        assert_eq!(
            event["item"]["content"][1]["image_url"],
            format!("data:image/jpeg;base64,{FRAME}")
        );

        let snapshot = own.serve(COMPACT, json!({}), None).await;
        assert!(!snapshot.is_error);
        assert_eq!(
            snapshot.content[1],
            json!({"type":"image","data":FRAME,"mimeType":"image/jpeg"})
        );
        assert_eq!(*camera.requests.lock().unwrap(), [REQUEST]);
        assert_eq!(camera.captures(), 0);

        let (started, ready) = tokio::sync::oneshot::channel();
        let (release_send, release) = tokio::sync::oneshot::channel();
        let (done, settled) = tokio::sync::oneshot::channel();
        *events.hold.lock().unwrap() = Some(HoldSend { started, release, done });
        drop(events);
        camera.frame(8, &[0xFF, 0xD8, 8, 0xD9]);
        ready.await.unwrap();
        camera.close();
        assert_eq!(second.recv().await, None);
        assert_eq!(bus.newest(FRESH), None);
        let _ = release_send.send(());
        assert!(settled.await.is_err());
        view.finish().await;
        assert_eq!(
            sent.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)
        );
        assert_eq!(camera.requests.lock().unwrap().len(), 1);
        assert_eq!(camera.stops(), 1);
    })
    .await;
    writeln!(
        stdout(),
        "starts=1 stops=1 second=7 vision=vis_7 snapshot and vision JPEG=fixture (4 bytes) stills=0 post-shutter=None"
    )
    .unwrap();
}
