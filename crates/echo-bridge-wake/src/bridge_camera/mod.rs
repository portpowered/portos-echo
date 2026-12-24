//! The Echo's camera: its source, the still capture a snapshot request owns with its shutter observation,
//! the repeating frame bus (`stream`) and the agent's own view (`OwnCamera`). The Port OS endpoint, the
//! wakes' presence watch and the call's vision read it; it sits below them all (ADR 0056, layer 3).
use crate::bridge_trace::Trace;
use base64::{Engine, engine::general_purpose::STANDARD};
pub use echo_camera::{Board, MuteCuts, Shutter};
use echo_contracts::endpoint::{GetSnapshot, MAX_SNAPSHOT_BYTES, Reply, SnapshotReply};
pub use echo_screen_server::CaptureError;
use echo_screen_server::{CameraLink, CameraRefused};
use serde_json::Value;
use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::{
    sync::{Mutex, watch},
    time::{Instant, sleep_until},
};

pub struct MediaFence(Option<(Arc<crate::bridge_world::Controller>, u64)>);

impl MediaFence {
    /// # Errors
    /// The camera is busy: the World has no camera epoch to fence on.
    pub fn new(trace: Option<&Trace>) -> Result<Self, Reply> {
        let Some(world) = trace.map(Trace::world) else {
            return Ok(Self(None));
        };
        let stamp = world.camera_epoch().ok_or_else(camera_busy)?;
        Ok(Self(Some((world, stamp))))
    }

    /// # Errors
    /// The camera epoch moved since the fence was taken.
    pub fn check(&self) -> Result<(), Reply> {
        if self
            .0
            .as_ref()
            .is_some_and(|(world, stamp)| world.camera_epoch() != Some(*stamp))
        {
            return Err(camera_busy());
        }
        Ok(())
    }

    pub async fn invalidated(&self) {
        let Some((world, _)) = &self.0 else {
            return std::future::pending().await;
        };
        let mut changes = world.park_changes();
        while self.check().is_ok() && changes.changed().await.is_ok() {}
    }
}

pub mod check;
#[cfg(test)]
#[path = "tests/media.rs"]
mod media_tests;
#[cfg(target_os = "android")]
mod native;
mod own;
#[path = "presence/fixture.rs"]
pub mod presence_fixture;
pub mod stream;
pub mod video;
#[cfg(target_os = "android")]
pub use native::NativeCamera;
pub use own::OwnCamera;
#[cfg(any(test, feature = "fake"))]
pub use own::fixture as own_tests;

/// A snapshot's window on a board with no fact or a slow legacy camera, and
/// the longest any board gets; `Camera::window` holds this board's
/// (`echo_camera::Board`).
pub const CAPTURE_WINDOW: Duration = echo_camera::SLOW_CAPTURE_WINDOW;
/// Port OS refuses a `sampledAtMs` more than 300 s from its own clock.
const SAMPLE_SKEW: Duration = Duration::from_secs(300);

/// The reason code of a camera refused because the Echo is muted.
pub const MUTED: &str = "CAMERA_MUTED";

/// What the microphone mute does to this board's camera (`echo_camera::mute_cuts`)
/// and the Echo's mute, as the screen shows it. The default knows no mute and
/// never refuses.
#[derive(Clone, Default)]
pub struct Mute {
    cuts: MuteCuts,
    muted: Option<watch::Receiver<bool>>,
}

impl Mute {
    #[must_use]
    pub fn new(cuts: MuteCuts, muted: watch::Receiver<bool>) -> Self {
        Self {
            cuts,
            muted: Some(muted),
        }
    }

    /// This Echo's board fact (`ro.product.device`) and the screen's mute.
    #[cfg(target_os = "android")]
    #[must_use]
    pub fn for_this_board(muted: watch::Receiver<bool>) -> Self {
        Self::new(Board::this().mute_cuts, muted)
    }

    fn muted(&self) -> bool {
        self.muted.as_ref().is_some_and(|muted| *muted.borrow())
    }

    /// The Echo is muted and its mute cuts this board's camera: refuse at once,
    /// with no capture attempt.
    #[must_use]
    pub fn refuses(&self) -> bool {
        self.cuts == MuteCuts::Camera && self.muted()
    }

    /// Whether the camera may open now with no capture asked for: the app's
    /// read of its characteristics ahead of the first still. Not while muted
    /// unless this board's mute is known to leave the camera alone.
    #[must_use]
    pub fn allows_warm(&self) -> bool {
        self.cuts == MuteCuts::MicOnly || !self.muted()
    }

    /// A camera failure while muted is the mute's, unless this board's mute is
    /// known to leave the camera alone: the fallback for a board with no fact.
    #[must_use]
    pub fn recode(&self, code: &'static str) -> &'static str {
        if matches!(code, "CAMERA_ERROR" | "TIMEOUT") && self.cuts != MuteCuts::MicOnly && self.muted() {
            MUTED
        } else {
            code
        }
    }

    /// Wait for the mute to change; never on a board whose mute leaves the
    /// camera on, or once the screen is gone.
    async fn changed(&mut self) {
        if self.cuts == MuteCuts::Camera
            && let Some(muted) = &mut self.muted
            && muted.changed().await.is_ok()
        {
            return;
        }
        std::future::pending::<()>().await;
    }
}

pub struct Sample {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub sampled_at: SystemTime,
    /// The app's exposure and timing report: numbers and fixed words only.
    pub capture: Option<echo_screen_server::CameraCapture>,
}

pub type CaptureFuture<'a> = Pin<Box<dyn Future<Output = Result<Sample, CaptureError>> + Send + 'a>>;

pub trait CameraSource: Send + Sync {
    fn available(&self) -> bool {
        true
    }

    /// The native app's camera stream, when this source captures through one.
    fn link(&self) -> Option<watch::Receiver<CameraLink>> {
        None
    }

    /// Start a fresh observation and publish its first unsafe transition.
    fn shutter(&self) -> watch::Receiver<Shutter>;

    /// Read the same active hardware observation at the reply commit boundary.
    fn shutter_now(&self) -> Shutter;

    /// Dropping the future cancels capture.
    fn capture(&self, deadline: Instant) -> CaptureFuture<'_>;

    /// Ask the app for a repeating capture; dropping the guard stops it.
    ///
    /// # Errors
    /// The source cannot stream; the default refuses.
    fn stream(&self, _request: stream::FrameRequest) -> Result<stream::RawStream, CaptureError> {
        Err(CaptureError::Unavailable)
    }

    /// Whether the attached app can send H.264 beside its frames.
    fn takes_video(&self) -> bool {
        false
    }

    /// As `stream`, with video beside the frames.
    ///
    /// # Errors
    /// The source cannot stream video; the default refuses.
    fn stream_video(
        &self,
        _frames: stream::FrameRequest,
        _video: video::VideoRequest,
    ) -> Result<(stream::RawStream, video::RawVideo), CaptureError> {
        Err(CaptureError::Unavailable)
    }
}

/// Clones share one capture lock: the endpoint handler and the agent's own
/// snapshot take turns on the same camera.
#[derive(Clone)]
pub struct Camera {
    pub source: Option<Arc<dyn CameraSource>>,
    capture: Arc<Mutex<()>>,
    /// The running stream's newest frame, which answers the agent's own
    /// snapshot during a call.
    streamed: stream::Newest,
    /// Refuses every camera path while a mute that cuts the camera is on.
    pub mute: Mute,
    /// The longest a snapshot takes, from the command's arrival: this board's
    /// fact, `CAPTURE_WINDOW` until one is bound.
    pub window: Duration,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            source: None,
            capture: Arc::default(),
            streamed: stream::Newest::default(),
            mute: Mute::default(),
            window: CAPTURE_WINDOW,
        }
    }
}

impl Camera {
    /// Keep observing the shutter while the caller prepares the inline report.
    ///
    /// # Errors
    /// The request is invalid, no camera is attached, the Echo is muted where
    /// that cuts the camera, the shutter is closed, or the capture failed.
    pub async fn reply<T>(
        &self,
        body: Value,
        received: Instant,
        trace: Option<&Trace>,
        prepare: impl FnOnce(SnapshotReply, i64) -> T,
    ) -> Result<T, Reply> {
        if !body.is_object() || serde_json::from_value::<GetSnapshot>(body).is_err() {
            return Err(Reply::refused("INVALID_REQUEST"));
        }
        let media = MediaFence::new(trace)?;
        // No camera path is permanent; a stream the app has not attached
        // yet is the snapshot group's retryable refusal.
        let source = self.source.as_ref().ok_or_else(unsupported)?;
        self.refuse_muted(trace)?;
        if !source.available() {
            return Err(camera_busy());
        }
        let deadline = received + self.window;
        if Instant::now() >= deadline {
            return Err(timed_out());
        }
        let _capture = self.capture.try_lock().map_err(|_| camera_busy())?;
        let (sample, shutter) = tokio::select! {
            biased;
            () = media.invalidated() => return Err(camera_busy()),
            result = capture(source.as_ref(), deadline, trace) => result.map_err(|reply| self.muted_failure(reply, trace))?,
        };
        media.check()?;
        // The T5 exposure check reads this row; it never holds pixels.
        let fields = serde_json::json!({"width": sample.width, "height": sample.height,
            "jpeg_bytes": sample.jpeg.len(), "capture": sample.capture});
        note(trace, "endpoint.snapshot_capture", fields);
        let (snapshot, sampled_at_ms) = sample.encode()?;
        let reply = prepare(snapshot, sampled_at_ms);
        check_commit(source.as_ref(), &shutter, deadline, trace)?;
        media.check()?;
        Ok(reply)
    }

    /// `CAMERA_MUTED` at once while a mute that cuts this board's camera is on.
    ///
    /// # Errors
    /// The Echo is muted and its mute cuts the camera.
    pub fn refuse_muted(&self, trace: Option<&Trace>) -> Result<(), Reply> {
        if self.mute.refuses() {
            note(
                trace,
                "endpoint.camera_muted",
                serde_json::json!({"board": "mute_cuts_camera"}),
            );
            return Err(Reply::refused(MUTED));
        }
        Ok(())
    }

    /// A failure while muted, on a board whose mute may cut the camera, is `CAMERA_MUTED`.
    fn muted_failure(&self, reply: Reply, trace: Option<&Trace>) -> Reply {
        let code = reply.code();
        if self.mute.recode(code) == code {
            return reply;
        }
        note(
            trace,
            "endpoint.camera_muted",
            serde_json::json!({"board": "failed_while_muted", "code": code}),
        );
        Reply::refused(MUTED)
    }
}

async fn capture(
    source: &dyn CameraSource,
    deadline: Instant,
    trace: Option<&Trace>,
) -> Result<(Sample, watch::Receiver<Shutter>), Reply> {
    let mut shutter = source.shutter();
    shutter_open(*shutter.borrow_and_update(), trace)?;
    check_commit(source, &shutter, deadline, trace)?;
    let sample = tokio::select! {
        biased;
        changed = shutter.changed() => {
            return Err(match (changed, *shutter.borrow()) {
                (Ok(()), Shutter::Closed | Shutter::Open) => shuttered(),
                _ => camera_error(),
            });
        }
        () = sleep_until(deadline) => return Err(timed_out()),
        result = source.capture(deadline) => result.map_err(|error| capture_failure(error, trace))?,
    };
    Ok((sample, shutter))
}

fn check_commit(
    source: &dyn CameraSource,
    shutter: &watch::Receiver<Shutter>,
    deadline: Instant,
    trace: Option<&Trace>,
) -> Result<(), Reply> {
    shutter_open(source.shutter_now(), trace)?;
    match shutter.has_changed() {
        Ok(false) => {}
        Ok(true) if *shutter.borrow() != Shutter::Unknown => return Err(shuttered()),
        _ => return Err(camera_error()),
    }
    if Instant::now() >= deadline {
        return Err(timed_out());
    }
    Ok(())
}

/// An unreadable shutter is `CAMERA_ERROR`, never a capture. On the Echo it
/// usually means the bridge cannot open the shutter's evdev node (it needs the
/// `input` group, ADR 0033), so the refusal leaves a fixed-reason trace row.
fn shutter_open(state: Shutter, trace: Option<&Trace>) -> Result<(), Reply> {
    match state {
        Shutter::Open => Ok(()),
        Shutter::Closed => Err(shuttered()),
        Shutter::Unknown => {
            note(
                trace,
                "endpoint.camera_error",
                serde_json::json!({"reason": "shutter input unavailable"}),
            );
            Err(camera_error())
        }
    }
}

fn capture_failure(error: CaptureError, trace: Option<&Trace>) -> Reply {
    match error {
        // A stream that detached mid-capture is retryable like contention.
        CaptureError::Unavailable | CaptureError::Busy => camera_busy(),
        CaptureError::PermissionDenied => {
            note(
                trace,
                "endpoint.camera_error",
                serde_json::json!({"reason": "camera permission denied"}),
            );
            camera_error()
        }
        CaptureError::Camera => camera_error(),
        CaptureError::Timeout => timed_out(),
    }
}

impl Sample {
    fn encode(self) -> Result<(SnapshotReply, i64), Reply> {
        if !(1..=1920).contains(&self.width)
            || !(1..=1080).contains(&self.height)
            || self.jpeg.is_empty()
            || self.jpeg.len() > MAX_SNAPSHOT_BYTES
        {
            return Err(camera_error());
        }
        let now = crate::bridge_time::now();
        let skew = now
            .duration_since(self.sampled_at)
            .or_else(|_| self.sampled_at.duration_since(now))
            .map_err(|_| camera_error())?;
        if skew > SAMPLE_SKEW {
            return Err(camera_error());
        }
        let sampled_at_ms = self
            .sampled_at
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()
            .and_then(|since| i64::try_from(since.as_millis()).ok())
            .ok_or_else(camera_error)?;
        let reply = SnapshotReply {
            width: self.width,
            height: self.height,
            data: STANDARD.encode(self.jpeg),
        };
        Ok((reply, sampled_at_ms))
    }
}

/// One trace row, when the run has a trace; the endpoint records through it too.
pub fn note(trace: Option<&Trace>, event: &'static str, fields: Value) {
    if let Some(trace) = trace {
        let _ = trace.clone().record(event, None, fields);
    }
}

fn shuttered() -> Reply {
    Reply::refused("SHUTTERED")
}

fn timed_out() -> Reply {
    Reply::refused("TIMEOUT")
}

fn camera_error() -> Reply {
    Reply::refused("CAMERA_ERROR")
}

fn unsupported() -> Reply {
    Reply::refused("NOT_SUPPORTED")
}

fn camera_busy() -> Reply {
    Reply::refused("CAMERA_BUSY")
}

/// Trace the native camera stream from its first state: attach, detach and the
/// fixed reason of the latest refused attach. Never a nonce, key or address.
pub async fn observe(source: Option<Arc<dyn CameraSource>>, trace: Option<Trace>) {
    if let Some(mut link) = source.and_then(|source| source.link()) {
        loop {
            let now = *link.borrow_and_update();
            let refused = now.refused.map(|reason| match reason {
                CameraRefused::Forbidden => "forbidden",
                CameraRefused::Unauthorized => "unauthorized",
                CameraRefused::Conflict => "conflict",
            });
            let session = if now.attached { "attached" } else { "detached" };
            let fields = serde_json::json!({ "session": session, "refused": refused });
            note(trace.as_ref(), "endpoint.camera", fields);
            if link.changed().await.is_err() {
                break;
            }
        }
    }
    std::future::pending::<()>().await;
}
