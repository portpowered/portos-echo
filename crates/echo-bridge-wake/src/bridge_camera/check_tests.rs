//! T1: the camera self-check over a scripted camera on a paused clock.
use super::{CHECK_WINDOW, Report, STREAM_WINDOW, Verdict, verdict};
use crate::bridge_camera::{
    Board, CAPTURE_WINDOW, Camera, CameraSource, CaptureError, CaptureFuture, Mute, MuteCuts, Sample, Shutter,
    stream::{Frame, FrameRequest, FrameSource, RawStream, StreamEnd, push_frame},
};
use echo_screen_server::{CameraCapture, CameraDescription};
use serde_json::json;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{sync::watch, time::Instant};

/// What the scripted app does with a still request.
#[derive(Clone, Copy)]
enum Still {
    /// A 1440x1080 JPEG after this long.
    After(Duration),
    Fails(CaptureError),
    Never,
}

struct Scripted {
    shutter: watch::Sender<Shutter>,
    still: Still,
    /// When each stream frame arrives after the stream starts.
    frames: Vec<Duration>,
    captures: AtomicUsize,
    streams: Mutex<Vec<FrameRequest>>,
}

impl CameraSource for Scripted {
    fn shutter(&self) -> watch::Receiver<Shutter> {
        self.shutter.subscribe()
    }

    fn shutter_now(&self) -> Shutter {
        *self.shutter.borrow()
    }

    fn capture(&self, _deadline: Instant) -> CaptureFuture<'_> {
        self.captures.fetch_add(1, Ordering::SeqCst);
        let still = self.still;
        Box::pin(async move {
            match still {
                Still::After(delay) => {
                    tokio::time::sleep(delay).await;
                    Ok(Sample {
                        jpeg: vec![0xFF; 120_000],
                        width: 1440,
                        height: 1080,
                        sampled_at: crate::bridge_time::now(),
                        capture: Some(report()),
                    })
                }
                Still::Fails(error) => Err(error),
                Still::Never => std::future::pending().await,
            }
        })
    }

    fn stream(&self, request: FrameRequest) -> Result<RawStream, CaptureError> {
        self.streams.lock().unwrap().push(request);
        let (frames, frames_rx) = watch::channel((0, None));
        let (ended, ended_rx) = watch::channel(None);
        let times = self.frames.clone();
        let task = tokio::spawn(async move {
            let started = Instant::now();
            for (seq, at) in (1..).zip(times) {
                tokio::time::sleep_until(started + at).await;
                let frame = Frame {
                    seq,
                    jpeg: vec![0xFF; 26_000],
                    width: 640,
                    height: 480,
                    sampled_at: crate::bridge_time::now(),
                };
                push_frame(&frames, frame);
            }
            std::future::pending::<()>().await;
        });
        Ok(RawStream {
            frames: frames_rx,
            ended: ended_rx,
            guard: Box::new((Abort(task), ended)),
        })
    }
}

struct Abort(tokio::task::JoinHandle<()>);

impl Drop for Abort {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// An Echo Show 5's report: a LEGACY front camera, 1600x1200 chosen.
fn report() -> CameraCapture {
    CameraCapture {
        ae: "unknown",
        warmup: "frames",
        frames: 15,
        exposure_ns: 0,
        iso: 0,
        open_ms: 300,
        configured_ms: 600,
        settled_ms: 1700,
        captured_ms: 2000,
        encoded_ms: 2150,
        source_width: 1600,
        source_height: 1200,
        image: None,
        camera: Some(CameraDescription {
            camera_id: "0".into(),
            facing: "front",
            level: "legacy",
            jpeg_sizes: vec!["1600x1200".into(), "1280x960".into(), "640x480".into()],
        }),
    }
}

fn camera(shutter: Shutter, still: Still, frames: &[u64]) -> (Camera, Arc<Scripted>) {
    let source = Arc::new(Scripted {
        shutter: watch::channel(shutter).0,
        still,
        frames: frames.iter().copied().map(Duration::from_millis).collect(),
        captures: AtomicUsize::new(0),
        streams: Mutex::default(),
    });
    let camera = Camera {
        source: Some(source.clone()),
        ..Camera::default()
    };
    (camera, source)
}

async fn run(camera: &Camera) -> (Report, Duration) {
    let started = Instant::now();
    let report = camera.check(false).await;
    (report, started.elapsed())
}

#[tokio::test(start_paused = true)]
async fn a_working_camera_reports_the_still_the_stream_and_the_chosen_camera_without_pixels() {
    let (camera, source) = camera(Shutter::Open, Still::After(Duration::from_millis(2200)), &[900, 1400]);
    let (report, elapsed) = run(&camera).await;
    assert_eq!(elapsed, Duration::from_millis(2200 + 1400));
    assert_eq!(
        serde_json::to_value(&report).unwrap(),
        json!({"version":1,"verdict":"ok","reason":null,"shutter":"open",
            "camera":{"camera_id":"0","facing":"front","level":"legacy",
                "jpeg_sizes":["1600x1200","1280x960","640x480"]},
            "still":{"code":"OK","width":1440,"height":1080,"jpeg_bytes":120_000,
                "source_width":1600,"source_height":1200,"ms":2200},
            "stream":{"code":"OK","frames":2,"width":640,"height":480,"first_frame_ms":900}})
    );
    assert_eq!(source.captures.load(Ordering::SeqCst), 1);
    let streams = source.streams.lock().unwrap();
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].interval, Duration::from_millis(500));
    assert_eq!(streams[0].max_duration, Duration::from_secs(3600));
}

#[tokio::test(start_paused = true)]
async fn a_closed_shutter_is_a_soft_verdict_and_opens_nothing() {
    let (camera, source) = camera(Shutter::Closed, Still::After(Duration::ZERO), &[100]);
    let (report, elapsed) = run(&camera).await;
    assert_eq!(elapsed, Duration::ZERO);
    assert_eq!(
        (report.verdict, report.reason),
        (Verdict::Shuttered, Some("shutter_closed"))
    );
    assert_eq!(
        (report.shutter, report.still.code, report.stream.code),
        ("closed", "SKIPPED", "SKIPPED")
    );
    assert_eq!(source.captures.load(Ordering::SeqCst), 0);
    assert!(source.streams.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_capture_failure_fails_with_the_snapshot_refusal() {
    let (camera, _) = camera(Shutter::Open, Still::Fails(CaptureError::Camera), &[100, 600]);
    let (report, _) = run(&camera).await;
    assert_eq!((report.verdict, report.reason), (Verdict::Failed, Some("still_failed")));
    assert_eq!(
        (report.still.code, report.still.width, report.camera),
        ("CAMERA_ERROR", None, None)
    );
    assert_eq!(report.stream.code, "OK");
}

#[tokio::test(start_paused = true)]
async fn a_still_that_never_arrives_times_out_at_the_snapshot_window_then_the_stream_runs() {
    let (camera, _) = camera(Shutter::Open, Still::Never, &[]);
    let (report, elapsed) = run(&camera).await;
    assert_eq!(
        (report.verdict, report.reason),
        (Verdict::Timeout, Some("still_timeout"))
    );
    assert_eq!((report.still.code, report.still.ms), ("TIMEOUT", 6000));
    assert_eq!((report.stream.code, report.stream.frames), ("TIMEOUT", 0));
    assert_eq!(elapsed, CHECK_WINDOW);
    assert_eq!(CHECK_WINDOW, CAPTURE_WINDOW + STREAM_WINDOW);
}

#[tokio::test(start_paused = true)]
async fn a_stream_with_one_frame_times_out_after_its_window() {
    let (camera, _) = camera(Shutter::Open, Still::After(Duration::from_millis(100)), &[700]);
    let (report, elapsed) = run(&camera).await;
    assert_eq!(
        (report.verdict, report.reason),
        (Verdict::Timeout, Some("stream_timeout"))
    );
    assert_eq!((report.stream.frames, report.stream.first_frame_ms), (1, Some(700)));
    assert_eq!(elapsed, Duration::from_millis(100) + STREAM_WINDOW);
}

#[tokio::test(start_paused = true)]
async fn no_camera_and_a_parked_bridge_fail_without_a_capture() {
    let (report, _) = run(&Camera::default()).await;
    assert_eq!((report.verdict, report.reason), (Verdict::Failed, Some("no_camera")));
    assert_eq!((report.shutter, report.still.code), ("unknown", "NOT_SUPPORTED"));

    let (camera, source) = camera(Shutter::Open, Still::After(Duration::ZERO), &[100]);
    let report = camera.check(true).await;
    assert_eq!((report.verdict, report.reason), (Verdict::Failed, Some("camera_busy")));
    assert_eq!(source.captures.load(Ordering::SeqCst), 0);
}

/// The Echo Show 5's still lands about 2.9 s after the command arrives, and
/// its reply still has to reach Port OS: the slow window holds it with room to
/// spare. The quick window refuses a still past 3 s, and every window bounds a
/// capture that never ends. The snapshot and the self-check share the window.
#[tokio::test(start_paused = true)]
async fn each_board_waits_its_own_window_for_a_still_and_no_longer() {
    for (device, still, code, ms) in [
        ("cronos", Still::After(Duration::from_millis(2900)), "OK", 2900),
        ("cronos", Still::After(Duration::from_millis(3200)), "OK", 3200),
        ("athena", Still::After(Duration::from_millis(2900)), "OK", 2900),
        ("athena", Still::After(Duration::from_millis(3200)), "TIMEOUT", 3000),
        ("cronos", Still::Never, "TIMEOUT", 6000),
        ("athena", Still::Never, "TIMEOUT", 3000),
        ("hypnos", Still::Never, "TIMEOUT", 6000),
    ] {
        let (mut camera, _) = camera(Shutter::Open, still, &[100, 600]);
        camera.window = Board::of(device).capture_window;
        let received = Instant::now();
        let snapshot = camera.reply(json!({}), received, None, |_, _| ()).await;
        let answered = snapshot.map_or_else(|refused| refused.code(), |()| "OK");
        assert_eq!(
            (answered, received.elapsed()),
            (code, Duration::from_millis(ms)),
            "{device}"
        );
        let (report, _) = run(&camera).await;
        assert_eq!((report.still.code, report.still.ms), (code, ms), "{device}");
    }
}

/// A muted Echo whose board fact is `cuts`.
fn muted(cuts: MuteCuts) -> Mute {
    Mute::new(cuts, watch::channel(true).1)
}

#[tokio::test(start_paused = true)]
async fn mute_that_cuts_the_camera_refuses_every_path_without_a_capture() {
    let (mut camera, source) = camera(Shutter::Open, Still::After(Duration::ZERO), &[100, 600]);
    camera.mute = muted(MuteCuts::Camera);
    let (report, elapsed) = run(&camera).await;
    assert_eq!(elapsed, Duration::ZERO);
    assert_eq!((report.verdict, report.reason), (Verdict::Muted, Some("muted")));
    assert_eq!(
        (report.shutter, report.still.code, report.stream.code),
        ("open", "CAMERA_MUTED", "SKIPPED")
    );
    let snapshot = camera.reply(json!({}), Instant::now(), None, |_, _| ()).await;
    assert_eq!(snapshot.unwrap_err().code(), "CAMERA_MUTED");
    let request = FrameRequest {
        interval: Duration::from_millis(500),
        max_bytes: 1000,
        max_duration: Duration::from_secs(1),
        look: false,
        look_hz: None,
        frames: true,
    };
    assert!(matches!(camera.start(request), Err(StreamEnd::Muted)));
    assert_eq!(source.captures.load(Ordering::SeqCst), 0);
    assert!(source.streams.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_mic_only_mute_still_captures_and_only_an_unknown_board_blames_a_failure_on_mute() {
    let (mut mic_only, source) = camera(Shutter::Open, Still::After(Duration::from_millis(100)), &[100, 600]);
    mic_only.mute = muted(MuteCuts::MicOnly);
    assert_eq!(run(&mic_only).await.0.verdict, Verdict::Ok);
    assert_eq!(source.captures.load(Ordering::SeqCst), 1);

    for (cuts, expected) in [
        (MuteCuts::Unknown, (Verdict::Muted, Some("muted"))),
        (MuteCuts::MicOnly, (Verdict::Failed, Some("still_failed"))),
    ] {
        let (mut failing, source) = camera(Shutter::Open, Still::Fails(CaptureError::Camera), &[]);
        failing.mute = muted(cuts);
        let (report, _) = run(&failing).await;
        assert_eq!((report.verdict, report.reason), expected, "{cuts:?}");
        assert_eq!(source.captures.load(Ordering::SeqCst), 1, "{cuts:?}");
    }
}

#[test]
fn the_app_reads_the_camera_ahead_of_a_still_only_while_mute_leaves_it_on() {
    for (cuts, muted_allows) in [
        (MuteCuts::Camera, false),
        (MuteCuts::Unknown, false),
        (MuteCuts::MicOnly, true),
    ] {
        let (muted, unmuted) = (watch::channel(true).1, watch::channel(false).1);
        assert_eq!(Mute::new(cuts, muted).allows_warm(), muted_allows, "{cuts:?}");
        assert!(Mute::new(cuts, unmuted).allows_warm(), "{cuts:?}");
    }
    // A bridge that knows no mute lets it warm, as it lets a snapshot run.
    assert!(Mute::default().allows_warm());
}

#[test]
fn verdicts_follow_the_shutter_then_the_still_then_the_stream() {
    use Shutter::{Closed, Open, Unknown};
    for (shutter, still, stream, expected) in [
        (Open, "OK", "OK", (Verdict::Ok, None)),
        (
            Closed,
            "SKIPPED",
            "SKIPPED",
            (Verdict::Shuttered, Some("shutter_closed")),
        ),
        // A shutter closed during the still or the stream is the same soft verdict.
        (
            Open,
            "SHUTTERED",
            "SKIPPED",
            (Verdict::Shuttered, Some("shutter_closed")),
        ),
        (Open, "OK", "SHUTTERED", (Verdict::Shuttered, Some("shutter_closed"))),
        (
            Unknown,
            "SKIPPED",
            "SKIPPED",
            (Verdict::Failed, Some("shutter_unreadable")),
        ),
        (
            Unknown,
            "NOT_SUPPORTED",
            "SKIPPED",
            (Verdict::Failed, Some("no_camera")),
        ),
        (Open, "TIMEOUT", "OK", (Verdict::Timeout, Some("still_timeout"))),
        (
            Open,
            "CAMERA_BUSY",
            "CAMERA_BUSY",
            (Verdict::Failed, Some("camera_busy")),
        ),
        (Open, "CAMERA_ERROR", "OK", (Verdict::Failed, Some("still_failed"))),
        (Open, "OK", "TIMEOUT", (Verdict::Timeout, Some("stream_timeout"))),
        (Open, "OK", "CAMERA_ERROR", (Verdict::Failed, Some("stream_failed"))),
        // Mute that cuts the camera comes first, even with the shutter closed.
        (Closed, "CAMERA_MUTED", "SKIPPED", (Verdict::Muted, Some("muted"))),
        (Open, "OK", "CAMERA_MUTED", (Verdict::Muted, Some("muted"))),
    ] {
        assert_eq!(
            verdict(shutter, still, stream),
            expected,
            "{shutter:?} {still} {stream}"
        );
    }
}
