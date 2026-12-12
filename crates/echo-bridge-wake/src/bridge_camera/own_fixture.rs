//! The agent's own camera over a fake source, for the snapshot, vision and voice tests.
use super::{Camera, Instant, OwnCamera, watch};
use crate::bridge_camera::{
    CameraSource, CaptureError, CaptureFuture, Sample, Shutter,
    stream::{Frame, FrameRequest, FrameUpdate, RawStream, push_frame},
};
use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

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
        if let Some(stream) = self.stream.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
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
            self.stream.lock().unwrap_or_else(PoisonError::into_inner).take();
        }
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
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request);
        let (frames, frames_rx) = watch::channel((0, None));
        let (ended, ended_rx) = watch::channel(None);
        *self.stream.lock().unwrap_or_else(PoisonError::into_inner) = Some(frames);
        Ok(RawStream {
            frames: frames_rx,
            ended: ended_rx,
            guard: Box::new((Stop(self.stops.clone()), ended)),
        })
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
    });
    let camera = Camera {
        source: Some(source.clone()),
        ..Camera::default()
    };
    let (_, paired) = watch::channel(endpoint.map(str::to_owned));
    (OwnCamera::new(camera, paired), source)
}
