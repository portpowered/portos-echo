//! The camera's repeating stream, for the realtime call's own view.
//!
//! The stream starts only on a fresh open shutter observation and stops at
//! the first closed or unreadable one: no frame is passed on after it. Frames
//! stay in memory; only their sequence, size and dimensions may be traced.
use super::{Camera, CaptureError, Shutter};
use echo_screen_server::CameraStreamRequest;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::watch, task::JoinHandle, time::Instant};

/// One verified frame from the app: `seq` rises strictly within a stream.
pub(crate) type Frame = echo_screen_server::CameraFrame;
pub(crate) type FrameRequest = CameraStreamRequest;

/// Why a stream did not start or stopped. Each has one fixed trace word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StreamEnd {
    /// No camera path on this device.
    Unsupported,
    /// The native app is not attached, went away or already streams.
    Unavailable,
    Shuttered,
    /// An unreadable shutter, a camera failure or a refused request.
    Camera,
    /// The app stopped at the request's longest duration.
    Expired,
}

impl StreamEnd {
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported",
            Self::Unavailable => "camera_unavailable",
            Self::Shuttered => "shutter",
            Self::Camera => "camera_error",
            Self::Expired => "max_duration",
        }
    }

    fn from_capture(error: CaptureError) -> Self {
        match error {
            CaptureError::Unavailable | CaptureError::Busy => Self::Unavailable,
            CaptureError::PermissionDenied | CaptureError::Camera => Self::Camera,
            CaptureError::Timeout => Self::Expired,
        }
    }
}

/// What a camera source hands back for a stream: the app's newest frame, its
/// own end report and whatever keeps the stream running until dropped.
pub(crate) struct RawStream {
    pub frames: watch::Receiver<Option<Arc<Frame>>>,
    pub ended: watch::Receiver<Option<CaptureError>>,
    pub guard: Box<dyn Send + Sync>,
}

/// A running stream. `frames` holds the newest frame passed on; `ended` its
/// end reason. Dropping the feed stops the stream.
pub(crate) struct FrameFeed {
    pub frames: watch::Receiver<Option<Arc<Frame>>>,
    pub ended: watch::Receiver<Option<StreamEnd>>,
    _task: Abort,
}

impl FrameFeed {
    /// A feed driven by the caller's own senders, for fakes.
    pub(crate) fn new(
        frames: watch::Receiver<Option<Arc<Frame>>>,
        ended: watch::Receiver<Option<StreamEnd>>,
        task: Option<JoinHandle<()>>,
    ) -> Self {
        Self {
            frames,
            ended,
            _task: Abort(task),
        }
    }
}

struct Abort(Option<JoinHandle<()>>);

impl Drop for Abort {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
        }
    }
}

/// Starts camera streams; the production source is the endpoint camera.
pub(crate) trait FrameSource: Send + Sync {
    /// # Errors
    /// The fixed reason the stream could not start.
    fn start(&self, request: FrameRequest) -> Result<FrameFeed, StreamEnd>;
}

impl FrameSource for Camera {
    fn start(&self, request: FrameRequest) -> Result<FrameFeed, StreamEnd> {
        let source = self.source.clone().ok_or(StreamEnd::Unsupported)?;
        if !source.available() {
            return Err(StreamEnd::Unavailable);
        }
        let mut shutter = source.shutter();
        safe(*shutter.borrow_and_update())?;
        let raw = source.stream(request).map_err(StreamEnd::from_capture)?;
        // The observation may have moved while the app took the request.
        if shutter.has_changed().unwrap_or(true) {
            return Err(StreamEnd::Shuttered);
        }
        let (frames, frames_rx) = watch::channel(None);
        let (ended, ended_rx) = watch::channel(None);
        let newest = Cleared(self.streamed.clone());
        let task = tokio::spawn(forward(raw, shutter, (frames, newest), ended));
        Ok(FrameFeed::new(frames_rx, ended_rx, Some(task)))
    }
}

/// The newest frame a running stream passed on and when, for the agent's own
/// snapshot during a call (`OwnCamera::serve`); none once the stream ended.
/// The clones of one camera share it.
#[derive(Clone, Default)]
pub(crate) struct Newest(Arc<Mutex<Option<Passed>>>);

/// A frame passed on, and when.
type Passed = (Arc<Frame>, Instant);

impl Newest {
    fn set(&self, frame: Option<Arc<Frame>>) {
        if let Ok(mut newest) = self.0.lock() {
            *newest = frame.map(|frame| (frame, Instant::now()));
        }
    }

    /// The newest frame of a running stream and its age, if younger than `fresh`.
    pub(super) fn fresh(&self, fresh: Duration) -> Option<(Arc<Frame>, Duration)> {
        let newest = self.0.lock().ok()?;
        let (frame, at) = newest.as_ref()?;
        let age = at.elapsed();
        (age < fresh).then(|| (frame.clone(), age))
    }
}

/// Clears the newest frame however the forwarding ends, an abort included.
struct Cleared(Newest);

impl Drop for Cleared {
    fn drop(&mut self) {
        self.0.set(None);
    }
}

fn safe(state: Shutter) -> Result<(), StreamEnd> {
    match state {
        Shutter::Open => Ok(()),
        Shutter::Closed => Err(StreamEnd::Shuttered),
        Shutter::Unknown => Err(StreamEnd::Camera),
    }
}

/// Pass the app's frames on while the shutter stays open. The first unsafe
/// observation, the app's end report or a detach ends the stream; dropping
/// the guard then tells the app to stop.
async fn forward(
    raw: RawStream,
    mut shutter: watch::Receiver<Shutter>,
    (frames, newest): (watch::Sender<Option<Arc<Frame>>>, Cleared),
    ended: watch::Sender<Option<StreamEnd>>,
) {
    let RawStream {
        frames: mut app,
        ended: mut ended_by_app,
        guard,
    } = raw;
    let end = loop {
        tokio::select! {
            biased;
            changed = shutter.changed() => break match (changed, *shutter.borrow()) {
                (Ok(()), Shutter::Closed | Shutter::Open) => StreamEnd::Shuttered,
                _ => StreamEnd::Camera,
            },
            changed = ended_by_app.changed() => {
                break changed.ok().and_then(|()| *ended_by_app.borrow()).map_or(StreamEnd::Unavailable, StreamEnd::from_capture);
            }
            changed = app.changed() => {
                if changed.is_err() {
                    break StreamEnd::Unavailable;
                }
                let frame = app.borrow_and_update().clone();
                if shutter.has_changed().unwrap_or(true) {
                    continue;
                }
                newest.0.set(frame.clone());
                frames.send_replace(frame);
            }
            () = frames.closed() => return,
        }
    };
    drop(newest);
    drop(guard);
    ended.send_replace(Some(end));
}
