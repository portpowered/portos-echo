use super::{Camera, CameraSource, CaptureError, CaptureFuture, OwnCamera, Shutter, stream};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use std::sync::{Arc, Mutex};
use tokio::{sync::watch, time::Instant};

#[path = "jpeg.rs"]
mod jpeg;

tokio::task_local! { pub static CAMERA: Arc<FakeCamera>; }

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Input {
    Open,
    Covered,
    Flat,
    Shifted,
}

pub struct FakeCamera {
    shutter: watch::Sender<Shutter>,
    active: Arc<Mutex<Option<Feed>>>,
    #[cfg(test)]
    requests: Mutex<Vec<stream::FrameRequest>>,
}

struct Feed {
    frames: watch::Sender<stream::FrameUpdate>,
    _end: watch::Sender<Option<CaptureError>>,
}

struct Lease(Arc<Mutex<Option<Feed>>>);

impl Drop for Lease {
    fn drop(&mut self) {
        if let Ok(mut active) = self.0.lock() {
            *active = None;
        }
    }
}

impl FakeCamera {
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            shutter: watch::channel(Shutter::Unknown).0,
            active: Arc::default(),
            #[cfg(test)]
            requests: Mutex::default(),
        })
    }

    #[must_use]
    pub fn own(self: Arc<Self>) -> OwnCamera {
        let camera = Camera {
            source: Some(self),
            ..Camera::default()
        };
        OwnCamera::new(camera, watch::channel(None).1)
    }

    /// # Errors
    /// The input frame does not decode.
    pub fn apply(&self, input: Input) -> Result<(), CaptureError> {
        match input {
            Input::Open | Input::Covered => {
                let shutter = if input == Input::Open {
                    Shutter::Open
                } else {
                    Shutter::Closed
                };
                self.set_shutter(shutter);
                Ok(())
            }
            Input::Flat | Input::Shifted => self.frame(decode(input)?),
        }
    }

    fn set_shutter(&self, value: Shutter) {
        self.shutter.send_if_modified(|shutter| {
            let changed = *shutter != value;
            *shutter = value;
            changed
        });
    }

    // Stdin may select a pattern before arming. Frames only exist while a reader owns the stream.
    fn frame(&self, jpeg: Vec<u8>) -> Result<(), CaptureError> {
        let active = self.active.lock().map_err(|_| CaptureError::Camera)?;
        if let Some(feed) = active.as_ref() {
            feed.frames.send_modify(|(count, current)| {
                *count += 1;
                *current = Some(Arc::new(stream::Frame {
                    seq: *count,
                    jpeg,
                    width: 32,
                    height: 32,
                    sampled_at: crate::bridge_time::now(),
                }));
            });
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn unknown(&self) {
        self.set_shutter(Shutter::Unknown);
    }

    /// # Panics
    /// The fake source refuses the frame.
    #[cfg(test)]
    pub fn invalid_frame(&self) {
        self.frame(vec![0]).unwrap();
    }

    /// # Panics
    /// The requests lock is poisoned.
    #[cfg(test)]
    pub fn requests(&self) -> Vec<stream::FrameRequest> {
        self.requests.lock().unwrap().clone()
    }

    /// # Panics
    /// The active stream lock is poisoned.
    #[cfg(test)]
    pub fn streaming(&self) -> bool {
        self.active.lock().unwrap().is_some()
    }
}

/// # Errors
/// The input is not a frame, or its fixture JPEG does not decode.
pub fn decode(input: Input) -> Result<Vec<u8>, CaptureError> {
    let encoded = match input {
        Input::Flat => jpeg::FLAT,
        Input::Shifted => jpeg::SHIFTED,
        _ => return Err(CaptureError::Camera),
    };
    STANDARD.decode(encoded).map_err(|_| CaptureError::Camera)
}

impl CameraSource for FakeCamera {
    fn shutter(&self) -> watch::Receiver<Shutter> {
        self.shutter.subscribe()
    }

    fn shutter_now(&self) -> Shutter {
        *self.shutter.borrow()
    }

    fn capture(&self, _deadline: Instant) -> CaptureFuture<'_> {
        Box::pin(async { Err(CaptureError::Unavailable) })
    }

    fn stream(&self, request: stream::FrameRequest) -> Result<stream::RawStream, CaptureError> {
        if !request.frames {
            return Err(CaptureError::Unavailable);
        }
        let mut active = self.active.lock().map_err(|_| CaptureError::Camera)?;
        if active.is_some() {
            return Err(CaptureError::Busy);
        }
        let (frames, frames_rx) = watch::channel((0, None));
        let (end, ended) = watch::channel(None);
        *active = Some(Feed { frames, _end: end });
        #[cfg(test)]
        self.requests.lock().unwrap().push(request);
        Ok(stream::RawStream {
            frames: frames_rx,
            ended,
            guard: Box::new(Lease(self.active.clone())),
        })
    }
}
