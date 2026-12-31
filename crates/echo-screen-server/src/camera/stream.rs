//! A repeating camera stream: the app captures at the bridge's interval and
//! uploads each JPEG with its own proof. Only the newest frame is kept, in
//! memory, for the stream's owner; nothing is logged or written.
//!
//! One stream per native connection, beside at most one still. The app pauses
//! its stream for a still and resumes it after the still's upload.
use super::{Camera, CaptureError, Event, Session, video, wire};
use crate::{cancelled, draining, screen_http::HttpState};
use axum::{
    body::{Body, Bytes, to_bytes},
    extract::{Path, Request, State},
    http::{HeaderMap, StatusCode},
};
use sha2::{Digest as _, Sha256};
use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::sync::watch;

pub(super) const SEQ: &str = "x-echo-camera-seq";
const WIDTH: &str = "x-echo-camera-width";
const HEIGHT: &str = "x-echo-camera-height";
const SAMPLED_AT: &str = "x-echo-camera-sampled-at-ms";
/// A stream end report is one small JSON object.
const MAX_END_BYTES: usize = 256;
/// The bounds the app accepts for a stream request.
const INTERVAL_MS: std::ops::RangeInclusive<u64> = 100..=60_000;
const MAX_MS: std::ops::RangeInclusive<u64> = 1_000..=3_600_000;
const MAX_BYTES: std::ops::RangeInclusive<usize> = 4_096..=super::MAX_JPEG_BYTES;
const LOOK_HZ: std::ops::RangeInclusive<u8> = 1..=10;

/// What the bridge asks of a stream: the capture interval, the most bytes one
/// JPEG may hold, and how long the app may stream before it stops by itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StreamRequest {
    pub interval: Duration,
    pub max_bytes: usize,
    pub max_duration: Duration,
    /// Request look samples from a peer with a sampler.
    pub look: bool,
    pub look_hz: Option<u8>,
    /// Existing JPEG consumers set this to true. False requests look samples only.
    pub frames: bool,
}

/// One verified stream frame. `seq` rises strictly within a stream.
#[derive(Debug, Eq, PartialEq)]
pub struct StreamFrame {
    pub seq: u64,
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub sampled_at: SystemTime,
}

/// The feed-local count of accepted JPEGs and the newest accepted frame.
type FrameUpdate = (u64, Option<Arc<StreamFrame>>);

/// The bridge's side of one stream. The newest frame replaces the last;
/// `ended` carries the app's reason when it stops by itself. The channels
/// close when the native connection goes. Dropping this stops the stream.
pub struct FrameStream {
    pub frames: watch::Receiver<Option<Arc<StreamFrame>>>,
    pub ended: watch::Receiver<Option<CaptureError>>,
    counted: watch::Receiver<FrameUpdate>,
    _guard: Guard,
}

impl FrameStream {
    /// Observe the newest JPEG and the number accepted in this stream, including
    /// updates overwritten before a receiver reads them. Each stream starts at zero.
    #[must_use]
    pub fn counted_frames(&self) -> watch::Receiver<(u64, Option<Arc<StreamFrame>>)> {
        self.counted.clone()
    }
}

pub(super) struct Active {
    pub(super) id: String,
    max_bytes: usize,
    last_seq: Option<u64>,
    frames: watch::Sender<Option<Arc<StreamFrame>>>,
    ended: watch::Sender<Option<CaptureError>>,
    counted: watch::Sender<FrameUpdate>,
    upload: Arc<tokio::sync::Mutex<()>>,
    pub(super) video: Option<video::Uplink>,
}

impl Camera {
    /// Ask the attached app for a stream.
    ///
    /// # Errors
    /// `Unavailable` without an app, `Busy` while another stream runs and
    /// `Camera` for a request outside the wire's bounds.
    pub fn stream(&self, camera_id: &str, request: StreamRequest) -> Result<FrameStream, CaptureError> {
        self.open_stream(camera_id, request, None).map(|(stream, _)| stream)
    }

    /// Start a stream, with the video rate, bitrate and queue when it has video;
    /// the stream and its id.
    pub(super) fn open_stream(
        &self,
        camera_id: &str,
        request: StreamRequest,
        video: Option<(u8, u32, video::Uplink)>,
    ) -> Result<(FrameStream, String), CaptureError> {
        let interval_ms = u64::try_from(request.interval.as_millis()).unwrap_or(u64::MAX);
        let max_ms = u64::try_from(request.max_duration.as_millis()).unwrap_or(u64::MAX);
        if !INTERVAL_MS.contains(&interval_ms)
            || !MAX_MS.contains(&max_ms)
            || !MAX_BYTES.contains(&request.max_bytes)
            || request.look_hz.is_some_and(|rate| !LOOK_HZ.contains(&rate))
        {
            return Err(CaptureError::Camera);
        }
        let mut lock = self.session.lock().map_err(|_| CaptureError::Camera)?;
        let session = lock.as_mut().ok_or(CaptureError::Unavailable)?;
        if session.stream.is_some() {
            return Err(CaptureError::Busy);
        }
        let id = hex::encode(rand::random::<[u8; 16]>());
        let event = Event::Stream {
            id: id.clone(),
            camera_id: camera_id.into(),
            interval_ms,
            max_bytes: request.max_bytes,
            max_ms,
            look: request.look,
            look_hz: request.look_hz,
            frames: request.frames,
            video: video.as_ref().map(|(fps, kbps, _)| (*fps, *kbps)),
        };
        session.events.try_send(event).map_err(|_| CaptureError::Unavailable)?;
        let (frames, frames_rx) = watch::channel(None);
        let (ended, ended_rx) = watch::channel(None);
        let (counted, counted_rx) = watch::channel((0, None));
        session.stream = Some(Active {
            id: id.clone(),
            max_bytes: request.max_bytes,
            last_seq: None,
            frames,
            ended,
            counted,
            upload: Arc::default(),
            video: video.map(|(_, _, uplink)| uplink),
        });
        let stream = FrameStream {
            frames: frames_rx,
            ended: ended_rx,
            counted: counted_rx,
            _guard: Guard {
                owner: self.clone(),
                id: id.clone(),
            },
        };
        Ok((stream, id))
    }

    pub(super) fn with_stream<T>(&self, nonce: &str, id: &str, act: impl FnOnce(&mut Session) -> T) -> Option<T> {
        let mut lock = self.session.lock().ok()?;
        let session = lock.as_mut().filter(|session| session.attached(nonce))?;
        session
            .stream
            .as_ref()
            .is_some_and(|active| active.id == id)
            .then(|| act(session))
    }
}

struct Guard {
    owner: Camera,
    id: String,
}

impl Drop for Guard {
    fn drop(&mut self) {
        if let Ok(mut lock) = self.owner.session.lock()
            && let Some(session) = lock.as_mut()
            && session.stream.as_ref().is_some_and(|active| active.id == self.id)
        {
            session.stream = None;
            // A full queue leaves the app to find the stream gone on its next upload.
            let _ = session.events.try_send(Event::StreamStop(self.id.clone()));
        }
    }
}

/// `POST /camera/v1/frames/{id}`: one stream frame, a batch of video units, the
/// app's report that it has no video, or its end report.
/// 409 tells the app the stream is gone, so it stops.
pub(crate) async fn frame(
    State(state): State<HttpState>,
    Path(id): Path<String>,
    request: Request,
) -> Result<StatusCode, StatusCode> {
    let camera = state.camera.as_ref().ok_or(StatusCode::NOT_FOUND)?;
    let (nonce, proof) = super::http::client(&state, &request)?;
    let nonce = nonce.to_owned();
    if !wire::opaque_id(&id) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let (parts, body) = request.into_parts();
    if video::is_batch(&parts.headers) {
        return batch(&state, camera, &nonce, &proof, &id, &parts.headers, body).await;
    }
    let metadata = Metadata::read(&parts.headers)?;
    let (limit, slot) = camera
        .with_stream(&nonce, &id, |session| {
            session
                .stream
                .as_ref()
                .map(|active| (active.max_bytes, active.upload.clone()))
        })
        .flatten()
        .ok_or(StatusCode::CONFLICT)?;
    let _upload = slot.try_lock_owned().map_err(|_| StatusCode::CONFLICT)?;
    let limit = if metadata.jpeg { limit } else { MAX_END_BYTES };
    let bytes = read(&state, body, limit, StatusCode::CONFLICT).await?;
    let core = state.core.lock().await;
    let key = core.camera_key().ok_or(StatusCode::UNAUTHORIZED)?;
    if !metadata.verify(key, &nonce, &proof, &id, &bytes) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    drop(core);
    if !metadata.jpeg
        && let Some(word) = video::refusal(&bytes)
    {
        let seq = wire::decimal::<u64>(metadata.seq).ok_or(StatusCode::BAD_REQUEST)?;
        return camera
            .with_stream(&nonce, &id, |session| refuse_video(session, seq, word))
            .ok_or(StatusCode::CONFLICT)?;
    }
    let result = metadata.result(bytes.into()).ok_or(StatusCode::BAD_REQUEST)?;
    camera
        .with_stream(&nonce, &id, |session| accept(session, result))
        .ok_or(StatusCode::CONFLICT)?
}

/// Read an upload's body while the pairing, the listener and the clock allow.
async fn read(state: &HttpState, body: Body, limit: usize, late: StatusCode) -> Result<Bytes, StatusCode> {
    let core = state.core.lock().await;
    core.camera_key().ok_or(StatusCode::UNAUTHORIZED)?;
    let revoke = core.revocation();
    drop(core);
    tokio::select! {
        biased;
        () = cancelled(revoke) => Err(StatusCode::UNAUTHORIZED),
        () = cancelled(state.stop.clone()) => Err(StatusCode::CONFLICT),
        () = draining(state.drain.clone()) => Err(StatusCode::CONFLICT),
        () = tokio::time::sleep(Duration::from_secs(3)) => Err(late),
        bytes = to_bytes(body, limit) => bytes.map_err(|_| StatusCode::PAYLOAD_TOO_LARGE),
    }
}

/// One signed batch of the stream's video units (`video`). Only a stream that is
/// over answers 409, which stops the app's; a late or doubled batch is just lost.
async fn batch(
    state: &HttpState,
    camera: &Camera,
    nonce: &str,
    proof: &[u8; 32],
    id: &str,
    headers: &HeaderMap,
    body: Body,
) -> Result<StatusCode, StatusCode> {
    let (limit, slot) = camera
        .with_stream(nonce, id, |session| video::slot(session))
        .flatten()
        .ok_or(StatusCode::CONFLICT)?;
    let _upload = slot.try_lock_owned().map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let bytes = read(state, body, limit, StatusCode::REQUEST_TIMEOUT).await?;
    let core = state.core.lock().await;
    let key = core.camera_key().ok_or(StatusCode::UNAUTHORIZED)?;
    let units = video::verified(key, nonce, proof, id, headers, &bytes)?;
    drop(core);
    camera
        .with_stream(nonce, id, |session| video::accept(session, units))
        .ok_or(StatusCode::CONFLICT)?
}

fn refuse_video(session: &mut Session, seq: u64, word: &'static str) -> Result<StatusCode, StatusCode> {
    let active = session.stream.as_mut().ok_or(StatusCode::CONFLICT)?;
    let uplink = active.video.as_ref().ok_or(StatusCode::CONFLICT)?;
    if active.last_seq.is_some_and(|last| seq <= last) {
        return Err(StatusCode::CONFLICT);
    }
    uplink.refuse(word);
    active.last_seq = Some(seq);
    Ok(StatusCode::NO_CONTENT)
}

fn accept(session: &mut Session, result: Result<StreamFrame, (u64, CaptureError)>) -> Result<StatusCode, StatusCode> {
    let active = session.stream.as_mut().ok_or(StatusCode::CONFLICT)?;
    let seq = match &result {
        Ok(frame) => frame.seq,
        Err((seq, _)) => *seq,
    };
    if active.last_seq.is_some_and(|last| seq <= last) {
        return Err(StatusCode::CONFLICT);
    }
    active.last_seq = Some(seq);
    match result {
        Ok(frame) => {
            let frame = Arc::new(frame);
            active.counted.send_modify(|(count, latest)| {
                *count += 1;
                *latest = Some(Arc::clone(&frame));
            });
            active.frames.send_replace(Some(frame));
        }
        Err((_, error)) => {
            active.ended.send_replace(Some(error));
            session.stream = None;
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

/// The signed fields of a frame upload. An end report has only its sequence.
struct Metadata<'a> {
    jpeg: bool,
    content_type: &'a str,
    seq: &'a str,
    width: &'a str,
    height: &'a str,
    sampled_at: &'a str,
}

impl<'a> Metadata<'a> {
    fn read(headers: &'a HeaderMap) -> Result<Self, StatusCode> {
        let content_type = wire::header(headers, "content-type").ok_or(StatusCode::UNSUPPORTED_MEDIA_TYPE)?;
        let seq = wire::header(headers, SEQ).ok_or(StatusCode::BAD_REQUEST)?;
        let jpeg = match content_type {
            "image/jpeg" => true,
            "application/json" => false,
            _ => return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE),
        };
        let field = |name| match (jpeg, wire::header(headers, name)) {
            (true, Some(value)) => Ok(value),
            (false, None) if !headers.contains_key(name) => Ok(""),
            _ => Err(StatusCode::BAD_REQUEST),
        };
        Ok(Self {
            jpeg,
            content_type,
            seq,
            width: field(WIDTH)?,
            height: field(HEIGHT)?,
            sampled_at: field(SAMPLED_AT)?,
        })
    }

    fn verify(&self, key: &[u8; 32], nonce: &str, proof: &[u8; 32], id: &str, bytes: &[u8]) -> bool {
        let digest = hex::encode(Sha256::digest(bytes));
        let fields = [
            "frame",
            id,
            self.seq,
            self.content_type,
            self.width,
            self.height,
            self.sampled_at,
            &digest,
        ];
        wire::verify(key, nonce, proof, &fields)
    }

    fn result(&self, bytes: Vec<u8>) -> Option<Result<StreamFrame, (u64, CaptureError)>> {
        let seq = wire::decimal::<u64>(self.seq)?;
        if !self.jpeg {
            return Some(Err((seq, wire::failure(&bytes)?)));
        }
        let width = wire::decimal::<u32>(self.width).filter(|value| (1..=1920).contains(value))?;
        let height = wire::decimal::<u32>(self.height).filter(|value| (1..=1080).contains(value))?;
        let millis = wire::decimal::<u64>(self.sampled_at)?;
        let sampled_at = SystemTime::UNIX_EPOCH.checked_add(Duration::from_millis(millis))?;
        (!bytes.is_empty()).then_some(Ok(StreamFrame {
            seq,
            jpeg: bytes,
            width,
            height,
            sampled_at,
        }))
    }
}

#[cfg(test)]
#[path = "stream_tests.rs"]
mod tests;
