use echo_contracts::endpoint::MAX_SNAPSHOT_BYTES as MAX_JPEG_BYTES;
use std::{
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, SystemTime},
};
use tokio::{
    sync::{OwnedMutexGuard, mpsc, oneshot, watch},
    time::Instant,
};

pub(crate) mod check;
pub(crate) mod http;
mod report;
pub(crate) mod stream;
mod video;
mod warm;
mod wire;

pub use check::{CameraCheck, CheckFuture};
pub use report::{CameraDescription, CaptureReport, ImageHealth};
pub use stream::{FrameStream, StreamFrame, StreamRequest};

/// How long a result whose capture already ended may take to send its body.
/// It bounds only stale reads; a live still's body runs to its capture deadline.
const STALE_UPLOAD_TIMEOUT: Duration = Duration::from_secs(3);

/// The most of the bridge's capture deadline a still is given on the wire
/// (`remainingMs`). It covers the slow boards' 6 s window
/// (`echo_camera::Board::capture_window`) with room to spare. The app's own
/// bound is `CameraWire.MAX_STILL_MS` in `apps/echo-screen`; keep them equal.
const STILL_BUDGET_MAX: Duration = Duration::from_millis(10_000);

/// The budget an app gets when its attach names none (`x-echo-camera-still-max-ms`
/// absent). Apps built before 2026-12-23 refuse a `remainingMs` above 3000 and
/// drop the event stream, so they are never sent more.
const LEGACY_STILL_BUDGET: Duration = Duration::from_millis(3000);

/// Kept off a still's `remainingMs` for its result to reach the bridge: the
/// event's delivery to the app, which starts the app's own clock that much
/// later, and the result's upload and check. The app's image or its own
/// `timeout` then arrives before the capture deadline.
const RESULT_RESERVE: Duration = Duration::from_millis(500);

pub struct Sample {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub sampled_at: SystemTime,
    /// The app's exposure and timing report, when it sends one.
    pub capture: Option<CaptureReport>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureError {
    Unavailable,
    Busy,
    PermissionDenied,
    Camera,
    Timeout,
}

type CaptureResult = Result<Sample, CaptureError>;

struct Pending {
    id: String,
    deadline: Instant,
    result: oneshot::Sender<CaptureResult>,
    // Dropping the pending capture ends any body read for this ID.
    retired: watch::Sender<()>,
    upload: Arc<tokio::sync::Mutex<()>>,
}

struct Upload {
    live: bool,
    deadline: Instant,
    retired: watch::Receiver<()>,
    _slot: OwnedMutexGuard<()>,
}

struct Session {
    nonce: String,
    /// The most `remainingMs` this app accepts, at most `STILL_BUDGET_MAX`.
    still_max: Duration,
    /// Whether this app knows the `h264` stream mode (`video::offered`).
    video: bool,
    generation: Arc<()>,
    events: mpsc::Sender<Event>,
    pending: Option<Pending>,
    retired: watch::Sender<()>,
    stale_upload: Arc<tokio::sync::Mutex<()>>,
    stream: Option<stream::Active>,
}

pub(super) enum Event {
    Capture {
        id: String,
        camera_id: String,
        deadline: Instant,
        /// The attached app's still budget cap (`Session::still_max`).
        max: Duration,
    },
    Cancel(String),
    Stream {
        id: String,
        camera_id: String,
        interval_ms: u64,
        max_bytes: usize,
        max_ms: u64,
        look: bool,
        look_hz: Option<u8>,
        frames: bool,
        /// H.264 beside the frames: its highest rate and its kbit/s.
        video: Option<(u8, u32)>,
    },
    StreamStop(String),
    /// A lower rate for the running stream's video, or a keyframe now.
    Video {
        id: String,
        fps: Option<u8>,
    },
}

/// Whether the native app holds the event stream, and the fixed reason its
/// latest attach was refused. Carries no nonce, key, address or capture ID.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Link {
    pub attached: bool,
    pub refused: Option<Refused>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refused {
    /// A browser-shaped or wrong-host request.
    Forbidden,
    /// A missing nonce or proof, a revoked pairing or a proof that does not verify.
    Unauthorized,
    /// Another stream already holds the camera.
    Conflict,
}

/// One native connection and at most one capture under its ownership.
#[derive(Clone)]
pub struct Camera {
    session: Arc<Mutex<Option<Session>>>,
    link: Arc<watch::Sender<Link>>,
    /// Names the still camera to an attaching app while the bridge allows (`warm`).
    warm: Arc<OnceLock<warm::Warm>>,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            session: Arc::default(),
            link: Arc::new(watch::channel(Link::default()).0),
            warm: Arc::default(),
        }
    }
}

impl Camera {
    /// Observe attach, detach and refused attach attempts.
    #[must_use]
    pub fn link(&self) -> watch::Receiver<Link> {
        self.link.subscribe()
    }

    fn linked(&self, attached: bool) {
        let next = Link {
            attached,
            refused: None,
        };
        self.link.send_if_modified(|link| std::mem::replace(link, next) != next);
    }

    pub(crate) fn refused(&self, reason: Refused) {
        self.link
            .send_if_modified(|link| link.refused.replace(reason) != Some(reason));
    }

    /// Let an attaching app read `camera_id`'s characteristics ahead of its
    /// first still while `allows` says the camera may open (`warm`). The first
    /// bind holds; an id the app would refuse binds nothing.
    pub fn warm_when(&self, camera_id: &str, allows: Arc<dyn Fn() -> bool + Send + Sync>) {
        if let Some(warm) = warm::Warm::new(camera_id, allows) {
            let _ = self.warm.set(warm);
        }
    }

    fn warm_header(&self) -> Option<axum::http::HeaderValue> {
        self.warm.get().and_then(warm::Warm::value)
    }

    #[must_use]
    pub fn connected(&self) -> bool {
        self.session
            .lock()
            .is_ok_and(|session| session.as_ref().is_some_and(|session| !session.events.is_closed()))
    }

    /// Request one capture. Dropping the future invalidates the result slot and
    /// notifies the owning stream so the app can close its camera resources.
    ///
    /// # Errors
    /// Reports a fixed camera failure, timeout, contention or missing app.
    pub async fn capture(&self, camera_id: &str, deadline: Instant) -> Result<Sample, CaptureError> {
        let (guard, result) = self.request(camera_id, deadline)?;
        let status = tokio::time::timeout_at(deadline, result).await;
        drop(guard);
        match status {
            Ok(Ok(result)) if Instant::now() < deadline => result,
            Ok(Err(_)) => Err(CaptureError::Unavailable),
            _ => Err(CaptureError::Timeout),
        }
    }

    fn request(
        &self,
        camera_id: &str,
        deadline: Instant,
    ) -> Result<(Capture, oneshot::Receiver<CaptureResult>), CaptureError> {
        let mut lock = self.session.lock().map_err(|_| CaptureError::Camera)?;
        if Instant::now() >= deadline {
            return Err(CaptureError::Timeout);
        }
        let session = lock.as_mut().ok_or(CaptureError::Unavailable)?;
        if session.pending.is_some() {
            return Err(CaptureError::Busy);
        }
        let id = hex::encode(rand::random::<[u8; 16]>());
        session
            .events
            .try_send(Event::Capture {
                id: id.clone(),
                camera_id: camera_id.into(),
                deadline,
                max: session.still_max,
            })
            .map_err(|_| CaptureError::Unavailable)?;
        let (result, received) = oneshot::channel();
        session.pending = Some(Pending {
            id: id.clone(),
            deadline,
            result,
            retired: watch::channel(()).0,
            upload: Arc::default(),
        });
        Ok((
            Capture {
                owner: self.clone(),
                id,
            },
            received,
        ))
    }

    fn attach(&self, nonce: String, still_max: Duration) -> Option<(Connection, mpsc::Receiver<Event>)> {
        let mut lock = self.session.lock().ok()?;
        if lock.is_some() {
            return None;
        }
        let (events, receiver) = mpsc::channel(8);
        let generation = Arc::new(());
        *lock = Some(Session {
            nonce: nonce.clone(),
            still_max: still_max.min(STILL_BUDGET_MAX),
            video: false,
            generation: generation.clone(),
            events,
            pending: None,
            retired: watch::channel(()).0,
            stale_upload: Arc::default(),
            stream: None,
        });
        self.linked(true);
        Some((
            Connection {
                owner: self.clone(),
                nonce,
                generation,
            },
            receiver,
        ))
    }

    /// Note that the app attached as `nonce` knows the `h264` stream mode.
    fn offer_video(&self, nonce: &str) {
        if let Ok(mut lock) = self.session.lock()
            && let Some(session) = lock.as_mut().filter(|session| session.nonce == nonce)
        {
            session.video = true;
        }
    }

    fn pending(&self, nonce: &str, id: &str) -> bool {
        self.session
            .lock()
            .is_ok_and(|lock| lock.as_ref().is_some_and(|session| session.owns(nonce, id)))
    }

    fn upload(&self, nonce: &str, id: &str) -> Option<Upload> {
        let lock = self.session.lock().ok()?;
        let session = lock.as_ref().filter(|session| session.attached(nonce))?;
        let pending = session.pending.as_ref().filter(|_| session.owns(nonce, id));
        // Stale results still require body authentication. Their reads cannot occupy a live slot.
        let (deadline, retired, slot) = match pending {
            Some(pending) => (pending.deadline, &pending.retired, &pending.upload),
            None => (
                Instant::now() + STALE_UPLOAD_TIMEOUT,
                &session.retired,
                &session.stale_upload,
            ),
        };
        Some(Upload {
            live: pending.is_some(),
            deadline,
            retired: retired.subscribe(),
            _slot: slot.clone().try_lock_owned().ok()?,
        })
    }

    fn accept(&self, nonce: &str, id: &str, result: Result<Sample, CaptureError>) -> bool {
        let Ok(mut lock) = self.session.lock() else {
            return false;
        };
        lock.as_mut()
            .filter(|session| session.owns(nonce, id))
            .and_then(|session| session.pending.take())
            .is_some_and(|pending| pending.result.send(result).is_ok())
    }

    fn streaming(&self, nonce: &str, id: &str) -> bool {
        self.with_stream(nonce, id, |_| ()).is_some()
    }

    fn authorized_nonce(&self, nonce: &str) -> bool {
        self.session
            .lock()
            .is_ok_and(|lock| lock.as_ref().is_some_and(|session| session.attached(nonce)))
    }
}

impl Session {
    fn attached(&self, nonce: &str) -> bool {
        self.nonce == nonce && !self.events.is_closed()
    }

    fn owns(&self, nonce: &str, id: &str) -> bool {
        self.attached(nonce)
            && self.pending.as_ref().is_some_and(|pending| {
                pending.id == id && !pending.result.is_closed() && Instant::now() < pending.deadline
            })
    }
}

struct Connection {
    owner: Camera,
    nonce: String,
    generation: Arc<()>,
}

impl Connection {
    fn current(&self) -> bool {
        self.owner
            .session
            .lock()
            .is_ok_and(|lock| lock.as_ref().is_some_and(|session| self.owns(session)))
    }

    fn owns(&self, session: &Session) -> bool {
        Arc::ptr_eq(&self.generation, &session.generation)
    }

    fn live(&self, event: &Event) -> bool {
        match event {
            Event::Capture { id, .. } => self.owner.pending(&self.nonce, id),
            Event::Stream { id, .. } | Event::Video { id, .. } => self.owner.streaming(&self.nonce, id),
            Event::Cancel(_) | Event::StreamStop(_) => self.current(),
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if let Ok(mut lock) = self.owner.session.lock()
            && lock.as_ref().is_some_and(|session| self.owns(session))
        {
            *lock = None;
            self.owner.linked(false);
        }
    }
}

struct Capture {
    owner: Camera,
    id: String,
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Ok(mut lock) = self.owner.session.lock()
            && let Some(session) = lock.as_mut()
            && session.pending.as_ref().is_some_and(|pending| pending.id == self.id)
        {
            session.pending = None;
            if session.events.try_send(Event::Cancel(self.id.clone())).is_err() {
                *lock = None;
                self.owner.linked(false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Camera, Event, LEGACY_STILL_BUDGET, Link, RESULT_RESERVE, Refused, STILL_BUDGET_MAX, wire};
    use std::time::Duration;
    use tokio::time::Instant;

    /// The still's `remainingMs` as the app would read it, for an app that
    /// names `still_max` and a capture deadline `window` from now.
    fn remaining_ms(still_max: Duration, window: Duration) -> serde_json::Value {
        let camera = Camera::default();
        let (_connection, mut events) = camera.attach("app".into(), still_max).unwrap();
        let (_capture, _result) = camera.request("0", Instant::now() + window).unwrap();
        let event = events.try_recv().unwrap();
        assert!(matches!(event, Event::Capture { .. }));
        let (name, data) = wire::named(Some(event)).unwrap();
        assert_eq!(name, "capture");
        serde_json::from_str::<serde_json::Value>(&data).unwrap()["remainingMs"].clone()
    }

    #[tokio::test(start_paused = true)]
    async fn a_still_gets_the_bridge_deadline_less_the_result_reserve_up_to_the_apps_cap() {
        let slow = Duration::from_secs(6);
        // A slow board's 6 s window reaches an app that names the cap, less the
        // 500 ms its result needs to come back before the bridge's deadline.
        assert_eq!(RESULT_RESERVE, Duration::from_millis(500));
        assert_eq!(remaining_ms(STILL_BUDGET_MAX, slow), 5500);
        // The server's cap holds whatever the deadline or the app's claim.
        assert_eq!(remaining_ms(STILL_BUDGET_MAX, Duration::from_secs(12)), 10_000);
        assert_eq!(remaining_ms(Duration::from_secs(60), Duration::from_secs(12)), 10_000);
        // An app that names no budget is never sent more than it accepts.
        assert_eq!(remaining_ms(LEGACY_STILL_BUDGET, slow), 3000);
        assert_eq!(remaining_ms(LEGACY_STILL_BUDGET, Duration::from_millis(2999)), 2499);
        // A deadline inside the reserve sends no capture: its result could not return.
        let camera = Camera::default();
        let (_connection, mut events) = camera.attach("app".into(), STILL_BUDGET_MAX).unwrap();
        let (_capture, _result) = camera.request("0", Instant::now() + RESULT_RESERVE).unwrap();
        assert!(wire::named(Some(events.try_recv().unwrap())).is_none());
    }

    #[test]
    fn link_follows_attach_refusal_and_detach() {
        let camera = Camera::default();
        let mut link = camera.link();
        assert_eq!(*link.borrow_and_update(), Link::default());
        camera.refused(Refused::Unauthorized);
        let unauthorized = Link {
            attached: false,
            refused: Some(Refused::Unauthorized),
        };
        assert_eq!(*link.borrow_and_update(), unauthorized);
        camera.refused(Refused::Unauthorized);
        assert!(!link.has_changed().unwrap(), "a repeated refusal is one state");

        let (connection, events) = camera.attach("first".into(), LEGACY_STILL_BUDGET).unwrap();
        let attached = Link {
            attached: true,
            refused: None,
        };
        assert_eq!(*link.borrow_and_update(), attached);
        assert!(camera.attach("second".into(), LEGACY_STILL_BUDGET).is_none());
        camera.refused(Refused::Conflict);
        let contended = Link {
            attached: true,
            refused: Some(Refused::Conflict),
        };
        assert_eq!(*link.borrow_and_update(), contended);

        drop(events);
        drop(connection);
        assert_eq!(*link.borrow_and_update(), Link::default());
        assert!(!camera.connected());
    }
}
