//! The agent's own camera over a fake source, for the snapshot, vision and voice tests.
use super::{Camera, Instant, OwnCamera, watch};
use crate::bridge_camera::{
    CameraSource, CaptureError, CaptureFuture, Sample, Shutter,
    stream::{Frame, FrameRequest, FrameUpdate, RawStream, push_frame},
    video::{RawVideo, VideoLink, VideoRequest, VideoUnit},
};
use std::{
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime},
};
use tokio::sync::mpsc;

/// A synthetic paired endpoint id, its compact form and another endpoint.
pub const FULL: &str = "port1/principals/p-synthetic/endpoints/0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
pub const COMPACT: &str = "me/ep/Dx4tPEtaaXiHlqW0w9Lh8A";
pub const OTHER: &str = "me/ep/AAAAAAAAAAAAAAAAAAAAAA";
/// The fake camera's four-byte JPEG, and the same bytes in base64.
pub const JPEG: [u8; 4] = [0xFF, 0xD8, 0xFF, 0xD9];
pub const FRAME: &str = "/9j/2Q==";

/// A camera with a shutter and a capture count; it never holds a real frame.
pub struct FakeCamera {
    shutter: watch::Sender<Shutter>,
    captures: AtomicUsize,
    /// The running stream's frame sender and the requests it was started with.
    stream: Mutex<Option<watch::Sender<FrameUpdate>>>,
    pub requests: Mutex<Vec<FrameRequest>>,
    stops: Arc<AtomicUsize>,
    /// Whether the app's camera session is attached.
    attached: AtomicBool,
    /// Whether the app knows the video mode; off, as an older app.
    video_app: AtomicBool,
    video: Mutex<Option<Video>>,
    pub video_requests: Mutex<Vec<VideoRequest>>,
    asks: Arc<Asks>,
}

/// The running video's unit queue and its refusal word.
struct Video {
    units: mpsc::Sender<VideoUnit>,
    refused: watch::Sender<Option<&'static str>>,
}

/// What the bridge asked the running encoder: a rate, or a keyframe (none).
#[derive(Default)]
struct Asks(Mutex<Vec<Option<u8>>>);

impl VideoLink for Asks {
    fn keyframe(&self) -> bool {
        held(&self.0).push(None);
        true
    }

    fn rate(&self, fps: u8) -> bool {
        held(&self.0).push(Some(fps));
        true
    }
}

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Stop(Arc<AtomicUsize>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

impl FakeCamera {
    pub fn close(&self) {
        self.set_shutter(Shutter::Closed);
    }

    pub(in crate::bridge_camera) fn set_shutter(&self, state: Shutter) {
        self.shutter.send_replace(state);
    }

    pub fn captures(&self) -> usize {
        self.captures.load(Ordering::SeqCst)
    }

    /// The app's next stream frame: `jpeg` at 640x480.
    pub fn frame(&self, seq: u64, jpeg: &[u8]) {
        let frame = Frame {
            seq,
            jpeg: jpeg.to_vec(),
            width: 640,
            height: 480,
            sampled_at: crate::bridge_time::now(),
        };
        if let Some(stream) = held(&self.stream).as_ref() {
            push_frame(stream, frame);
        }
    }

    /// How many streams the bridge has stopped.
    pub fn stops(&self) -> usize {
        self.stops.load(Ordering::SeqCst)
    }

    /// The app's camera session detaches (`false`), which ends its stream as
    /// the exchange does, or attaches again.
    pub fn attach(&self, attached: bool) {
        self.attached.store(attached, Ordering::SeqCst);
        if !attached {
            held(&self.stream).take();
            held(&self.video).take();
        }
    }

    /// The attached app knows the video mode from now on.
    pub fn offer_video(&self) {
        self.video_app.store(true, Ordering::SeqCst);
    }

    /// The app's next H.264 unit; false when no video runs or its queue is full.
    pub fn unit(&self, seq: u64, keyframe: bool, data: &[u8]) -> bool {
        let unit = VideoUnit {
            seq,
            data: data.to_vec(),
            keyframe,
            captured_at: SystemTime::UNIX_EPOCH + Duration::from_millis(33 * seq),
        };
        held(&self.video)
            .as_ref()
            .is_some_and(|video| video.units.try_send(unit).is_ok())
    }

    /// The app goes on without video: `no_encoder`, `session` or `encoder`.
    pub fn refuse_video(&self, word: &'static str) {
        if let Some(video) = held(&self.video).as_ref() {
            video.refused.send_replace(Some(word));
        }
    }

    /// The rates asked of the encoder so far, with none for a keyframe.
    pub fn video_asks(&self) -> Vec<Option<u8>> {
        held(&self.asks.0).clone()
    }
}

impl CameraSource for FakeCamera {
    fn available(&self) -> bool {
        self.attached.load(Ordering::SeqCst)
    }

    fn shutter(&self) -> watch::Receiver<Shutter> {
        self.shutter.subscribe()
    }

    fn shutter_now(&self) -> Shutter {
        *self.shutter.borrow()
    }

    fn stream(&self, request: FrameRequest) -> Result<RawStream, CaptureError> {
        held(&self.requests).push(request);
        let (frames, frames_rx) = watch::channel((0, None));
        let (ended, ended_rx) = watch::channel(None);
        *held(&self.stream) = Some(frames);
        Ok(RawStream {
            frames: frames_rx,
            ended: ended_rx,
            guard: Box::new((Stop(self.stops.clone()), ended)),
        })
    }

    fn takes_video(&self) -> bool {
        self.video_app.load(Ordering::SeqCst)
    }

    fn stream_video(&self, request: FrameRequest, video: VideoRequest) -> Result<(RawStream, RawVideo), CaptureError> {
        held(&self.video_requests).push(video);
        let (units, mut next) = mpsc::channel(30);
        let (refused, refused_rx) = watch::channel(None);
        *held(&self.video) = Some(Video { units, refused });
        let raw = RawVideo {
            units: Box::new(move |cx| next.poll_recv(cx)),
            refused: refused_rx,
            link: self.asks.clone(),
        };
        Ok((self.stream(request)?, raw))
    }

    fn capture(&self, _deadline: Instant) -> CaptureFuture<'_> {
        self.captures.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Ok(Sample {
                jpeg: JPEG.to_vec(),
                width: 2,
                height: 1,
                sampled_at: crate::bridge_time::now(),
                capture: None,
            })
        })
    }
}

/// The agent's view of a fake camera on an endpoint paired as `endpoint`.
pub fn own_camera(endpoint: Option<&str>) -> (OwnCamera, Arc<FakeCamera>) {
    let source = Arc::new(FakeCamera {
        shutter: watch::channel(Shutter::Open).0,
        captures: AtomicUsize::new(0),
        stream: Mutex::default(),
        requests: Mutex::default(),
        stops: Arc::default(),
        attached: AtomicBool::new(true),
        video_app: AtomicBool::new(false),
        video: Mutex::default(),
        video_requests: Mutex::default(),
        asks: Arc::default(),
    });
    let camera = Camera {
        source: Some(source.clone()),
        ..Camera::default()
    };
    let (_, paired) = watch::channel(endpoint.map(str::to_owned));
    (OwnCamera::new(camera, paired), source)
}
