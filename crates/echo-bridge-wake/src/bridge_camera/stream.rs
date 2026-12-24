//! The endpoint camera's repeating feed and its shutter observation.
use super::{
    Camera, CameraSource, CaptureError, Mute, Shutter,
    video::{RawVideo, VideoEnd, VideoRequest, VideoUnsupported},
};
use echo_screen_server::CameraStreamRequest;
use std::sync::Arc;
use tokio::sync::watch;

#[path = "bus.rs"]
pub mod bus;
pub use bus::{FrameBus, FrameSub, Newest};

/// One verified frame from the app: `seq` rises strictly within a stream.
pub type Frame = echo_screen_server::CameraFrame;
pub type FrameRequest = CameraStreamRequest;
pub type FrameUpdate = (u64, Option<Arc<Frame>>);

#[cfg(any(test, feature = "fake"))]
pub fn push_frame(frames: &watch::Sender<FrameUpdate>, frame: Frame) {
    frames.send_modify(|(count, latest)| {
        *count += 1;
        *latest = Some(Arc::new(frame));
    });
}

/// Why a stream did not start or stopped. Each has one fixed trace word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StreamEnd {
    /// No camera path on this device.
    Unsupported,
    /// The native app is not attached, went away or already streams.
    Unavailable,
    Shuttered,
    /// The Echo is muted and its mute cuts this board's camera.
    Muted,
    /// An unreadable shutter, a camera failure or a refused request.
    Camera,
    /// The app stopped at the request's longest duration.
    Expired,
}

impl StreamEnd {
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported",
            Self::Unavailable => "camera_unavailable",
            Self::Shuttered => "shutter",
            Self::Muted => "muted",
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

/// The native stream and the guard that stops it synchronously on drop.
pub struct RawStream {
    pub frames: watch::Receiver<FrameUpdate>,
    pub ended: watch::Receiver<Option<CaptureError>>,
    pub guard: Box<dyn Send + Sync>,
}

impl RawStream {
    #[must_use]
    pub fn native(stream: echo_screen_server::CameraFrameStream) -> Self {
        Self {
            frames: stream.counted_frames(),
            ended: stream.ended.clone(),
            guard: Box::new(stream),
        }
    }
}

/// A started feed, with its video when that was asked for.
pub type Started = (FrameFeed, Option<RawVideo>);

/// The upstream feed owned by the bus. Its guard stays with the owner while
/// the forwarding task waits on a clone of the observations.
pub struct FrameFeed {
    watch: FeedWatch,
    guard: Box<dyn Send + Sync>,
}

impl FrameFeed {
    #[cfg(any(test, feature = "fake"))]
    #[must_use]
    pub fn new(
        mut frames: watch::Receiver<Option<Arc<Frame>>>,
        ended: watch::Receiver<Option<StreamEnd>>,
        task: Option<tokio::task::JoinHandle<()>>,
    ) -> Self {
        struct Abort(Option<tokio::task::JoinHandle<()>>);

        impl Drop for Abort {
            fn drop(&mut self) {
                if let Some(task) = self.0.take() {
                    task.abort();
                }
            }
        }

        // The legacy fixture drives one frame at a time through its own watch.
        // The bus's coalescing tests use the counted camera source instead.
        let first = frames.borrow_and_update().clone();
        let (updates, observed) = watch::channel((u64::from(first.is_some()), first));
        let adapter = tokio::spawn(async move {
            while frames.changed().await.is_ok() {
                let frame = frames.borrow_and_update().clone();
                updates.send_modify(|(count, latest)| {
                    *count += u64::from(frame.is_some());
                    *latest = frame;
                });
            }
        });
        Self {
            watch: FeedWatch {
                frames: observed,
                end: FeedEnd::Fake(ended),
            },
            guard: Box::new((Abort(task), Abort(Some(adapter)))),
        }
    }

    pub(super) fn watch(&self) -> FeedWatch {
        self.watch.clone()
    }

    pub(super) fn reason(&self) -> Option<StreamEnd> {
        self.while_live(|| ()).err()
    }

    pub(super) fn frame_count(&self) -> u64 {
        self.watch.frames.borrow().0
    }

    /// Keep revocation from interleaving with one poll of a pending send.
    /// The observations are released before the caller can yield.
    pub(super) fn while_live<T>(&self, work: impl FnOnce() -> T) -> Result<T, StreamEnd> {
        let checked = |end: Option<StreamEnd>| match end.or_else(|| closed(&self.watch.frames)) {
            Some(end) => Err(end),
            None => Ok(work()),
        };
        match &self.watch.end {
            FeedEnd::Native {
                shutter, mute, ended, ..
            } => {
                let shutter_state = shutter.borrow();
                let failure = ended.borrow();
                checked(
                    shutter_end(shutter, *shutter_state)
                        .or_else(|| mute.refuses().then_some(StreamEnd::Muted))
                        .or_else(|| failure.map(StreamEnd::from_capture))
                        .or_else(|| closed(ended)),
                )
            }
            #[cfg(any(test, feature = "fake"))]
            FeedEnd::Fake(ended) => {
                let failure = ended.borrow();
                checked((*failure).or_else(|| closed(ended)))
            }
        }
    }

    /// Keep observing the same shutter while the cadence or the video changes.
    pub(super) fn replace(
        self,
        request: FrameRequest,
        video: Option<VideoRequest>,
        restart: impl FnOnce() -> Result<Started, StreamEnd>,
    ) -> Result<Started, StreamEnd> {
        let Self { watch, guard } = self;
        // The exchange cannot accept a new stream until the previous guard is gone.
        drop(guard);
        match watch.end {
            FeedEnd::Native {
                shutter, source, mute, ..
            } => {
                drop(restart);
                native_feed(source, shutter, mute, request, video)
            }
            #[cfg(any(test, feature = "fake"))]
            FeedEnd::Fake(_) => restart(),
        }
    }
}

#[derive(Clone)]
pub(super) struct FeedWatch {
    pub(super) frames: watch::Receiver<FrameUpdate>,
    end: FeedEnd,
}

#[derive(Clone)]
enum FeedEnd {
    Native {
        source: Arc<dyn CameraSource>,
        shutter: watch::Receiver<Shutter>,
        mute: Mute,
        ended: watch::Receiver<Option<CaptureError>>,
    },
    #[cfg(any(test, feature = "fake"))]
    Fake(watch::Receiver<Option<StreamEnd>>),
}

impl FeedWatch {
    pub(super) async fn changed(&mut self) {
        match &mut self.end {
            FeedEnd::Native {
                shutter, mute, ended, ..
            } => {
                tokio::select! {
                    _ = shutter.changed() => {}
                    () = mute.changed() => {}
                    _ = ended.changed() => {}
                    _ = self.frames.changed() => {}
                }
            }
            #[cfg(any(test, feature = "fake"))]
            FeedEnd::Fake(ended) => {
                tokio::select! {
                    _ = ended.changed() => {}
                    _ = self.frames.changed() => {}
                }
            }
        }
    }
}

fn closed<T>(receiver: &watch::Receiver<T>) -> Option<StreamEnd> {
    receiver.has_changed().is_err().then_some(StreamEnd::Unavailable)
}

fn shutter_end(shutter: &watch::Receiver<Shutter>, observed: Shutter) -> Option<StreamEnd> {
    match shutter.has_changed() {
        Ok(false) => None,
        Ok(true) if observed != Shutter::Unknown => Some(StreamEnd::Shuttered),
        _ => Some(StreamEnd::Camera),
    }
}

/// Starts camera feeds; the production source is the endpoint camera.
pub trait FrameSource: Send + Sync {
    /// # Errors
    /// The fixed reason the stream could not start.
    fn start(&self, request: FrameRequest) -> Result<FrameFeed, StreamEnd>;

    /// Whether `start_video` can give video, asked before a running stream is
    /// stopped for it.
    ///
    /// # Errors
    /// Why there would be none; the default source has no video.
    fn video_ready(&self) -> Result<(), VideoEnd> {
        Err(VideoEnd::Unsupported(VideoUnsupported::App))
    }

    /// As `start`, with video beside the frames.
    ///
    /// # Errors
    /// The fixed reason the stream could not start.
    fn start_video(&self, _request: FrameRequest, _video: VideoRequest) -> Result<(FrameFeed, RawVideo), StreamEnd> {
        Err(StreamEnd::Unsupported)
    }

    fn shared_stream(&self) -> Option<Newest> {
        None
    }
}

impl Camera {
    /// The source and a fresh shutter observation, when the camera may stream.
    fn observed(&self) -> Result<(Arc<dyn CameraSource>, watch::Receiver<Shutter>), StreamEnd> {
        let source = self.source.clone().ok_or(StreamEnd::Unsupported)?;
        if self.mute.refuses() {
            return Err(StreamEnd::Muted);
        }
        if !source.available() {
            return Err(StreamEnd::Unavailable);
        }
        let mut shutter = source.shutter();
        match *shutter.borrow_and_update() {
            Shutter::Open => {}
            Shutter::Closed => return Err(StreamEnd::Shuttered),
            Shutter::Unknown => return Err(StreamEnd::Camera),
        }
        Ok((source, shutter))
    }
}

impl FrameSource for Camera {
    fn start(&self, request: FrameRequest) -> Result<FrameFeed, StreamEnd> {
        let (source, shutter) = self.observed()?;
        native_feed(source, shutter, self.mute.clone(), request, None).map(|(feed, _)| feed)
    }

    fn video_ready(&self) -> Result<(), VideoEnd> {
        let (source, _) = self.observed().map_err(VideoEnd::Stopped)?;
        if source.takes_video() {
            Ok(())
        } else {
            Err(VideoEnd::Unsupported(VideoUnsupported::App))
        }
    }

    fn start_video(&self, request: FrameRequest, video: VideoRequest) -> Result<(FrameFeed, RawVideo), StreamEnd> {
        let (source, shutter) = self.observed()?;
        let (feed, video) = native_feed(source, shutter, self.mute.clone(), request, Some(video))?;
        Ok((feed, video.ok_or(StreamEnd::Camera)?))
    }

    fn shared_stream(&self) -> Option<Newest> {
        Some(self.streamed.clone())
    }
}

fn native_feed(
    source: Arc<dyn CameraSource>,
    shutter: watch::Receiver<Shutter>,
    mute: Mute,
    request: FrameRequest,
    video: Option<VideoRequest>,
) -> Result<Started, StreamEnd> {
    if let Some(end) = shutter_end(&shutter, *shutter.borrow()) {
        return Err(end);
    }
    let (raw, video) = match video {
        None => source.stream(request).map(|raw| (raw, None)),
        Some(video) => source
            .stream_video(request, video)
            .map(|(raw, video)| (raw, Some(video))),
    }
    .map_err(StreamEnd::from_capture)?;
    if let Some(end) = shutter_end(&shutter, *shutter.borrow()) {
        return Err(end);
    }
    let feed = FrameFeed {
        watch: FeedWatch {
            frames: raw.frames,
            end: FeedEnd::Native {
                source,
                shutter,
                mute,
                ended: raw.ended,
            },
        },
        guard: raw.guard,
    };
    Ok((feed, video))
}
