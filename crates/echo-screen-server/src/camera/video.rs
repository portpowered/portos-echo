//! The stream's H.264 half: the app posts its encoder's access units in signed
//! batches (`POST /camera/v1/frames/{id}` with `CONTENT_TYPE`), beside the one
//! JPEG a second the same stream still sends. Units stay in memory and only
//! their number, size and time may be logged.
//!
//! The app sends a batch when the previous one was answered, holding every
//! unit encoded meanwhile, so a unit waits for at most one loopback round trip.
//! Units are numbered: after a lost one the queue takes nothing until the next
//! keyframe, so its reader never sees a unit it cannot decode.
use super::{Camera, CaptureError, Event, FrameStream, Session, StreamRequest, wire};
use axum::http::{HeaderMap, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::sync::{mpsc, watch};

/// Sent on attach by an app that knows the `h264` stream mode. Unsigned on
/// purpose, as `STILL_MAX` is: changing it only turns the video off or on.
const VIDEO: &str = "x-echo-camera-video";
const MODE: &str = "h264";
pub(super) const CONTENT_TYPE: &str = "application/x-echo-h264";
/// Bounds the app keeps too (`VideoUplink` in `apps/echo-screen`); keep them equal.
const MAX_UNIT_BYTES: usize = 256 * 1024;
const MAX_BATCH_BYTES: usize = 512 * 1024;
const MAX_BATCH_UNITS: usize = 32;
/// Each unit in a batch: its length (`u32`), its flags (one byte) and its
/// capture time in microseconds since 1970 (`u64`), big-endian, then its bytes.
const UNIT_HEADER: usize = 13;
const KEYFRAME: u8 = 1;
/// One second at the highest rate. A reader further behind loses the rest up to
/// the next keyframe.
const QUEUE: usize = 30;
const FPS: std::ops::RangeInclusive<u8> = 1..=30;
const KBPS: std::ops::RangeInclusive<u32> = 100..=4_000;

/// One H.264 access unit in Annex-B form; a keyframe starts with its SPS and PPS.
#[derive(Debug, Eq, PartialEq)]
pub struct VideoUnit {
    /// The unit's number in its stream; a gap is lost units.
    pub seq: u64,
    pub data: Vec<u8>,
    pub keyframe: bool,
    pub captured_at: SystemTime,
}

/// The video of one stream, held beside its `FrameStream`. The channels close
/// with the stream.
pub struct VideoStream {
    pub units: mpsc::Receiver<VideoUnit>,
    /// The app's fixed word once it goes on with JPEG frames alone:
    /// `no_encoder`, `session` or `encoder`.
    pub refused: watch::Receiver<Option<&'static str>>,
    pub control: VideoControl,
}

/// Asks the app for a keyframe or a rate while the stream runs.
#[derive(Clone)]
pub struct VideoControl {
    owner: Camera,
    id: String,
}

impl VideoControl {
    /// Whether the request was queued for the app.
    #[must_use]
    pub fn keyframe(&self) -> bool {
        self.ask(None)
    }

    /// Ask for at most `fps` frames a second; the app never exceeds the rate
    /// the stream was started with. False for a rate outside 1 to 30 too.
    #[must_use]
    pub fn rate(&self, fps: u8) -> bool {
        FPS.contains(&fps) && self.ask(Some(fps))
    }

    fn ask(&self, fps: Option<u8>) -> bool {
        self.owner.session.lock().is_ok_and(|lock| {
            lock.as_ref().is_some_and(|session| {
                session.stream.as_ref().is_some_and(|active| active.id == self.id) && ask(session, &self.id, fps)
            })
        })
    }
}

/// A rate, or a keyframe when none is given.
fn ask(session: &Session, id: &str, fps: Option<u8>) -> bool {
    let event = Event::Video { id: id.to_owned(), fps };
    session.events.try_send(event).is_ok()
}

/// The bridge's end of the unit queue, owned by the stream's `Active`.
pub(super) struct Uplink {
    units: mpsc::Sender<VideoUnit>,
    refused: watch::Sender<Option<&'static str>>,
    /// The number the next unit has when none is lost.
    next: u64,
    /// Whether the reader can decode the next unit without a keyframe.
    intact: bool,
    /// A keyframe was asked for and none has been queued since: a stalled
    /// reader costs one request, then waits for the encoder's own keyframe.
    asked: bool,
    pub(super) upload: Arc<tokio::sync::Mutex<()>>,
}

impl Camera {
    /// Whether the attached app knows the `h264` stream mode.
    #[must_use]
    pub fn takes_video(&self) -> bool {
        self.session
            .lock()
            .is_ok_and(|lock| lock.as_ref().is_some_and(|session| session.video))
    }

    /// Ask the attached app for a stream with H.264 beside its JPEG frames, at
    /// most `fps` frames a second and a constant `kbps`.
    ///
    /// # Errors
    /// As `stream`; `Unavailable` too for an app without the mode (`takes_video`).
    pub fn stream_with_video(
        &self,
        camera_id: &str,
        request: StreamRequest,
        fps: u8,
        kbps: u32,
    ) -> Result<(FrameStream, VideoStream), CaptureError> {
        if !FPS.contains(&fps) || !KBPS.contains(&kbps) {
            return Err(CaptureError::Camera);
        }
        if !self.takes_video() {
            return Err(CaptureError::Unavailable);
        }
        let (units, units_rx) = mpsc::channel(QUEUE);
        let (refused, refused_rx) = watch::channel(None);
        let uplink = Uplink {
            units,
            refused,
            next: 1,
            intact: false,
            asked: false,
            upload: Arc::default(),
        };
        let (frames, id) = self.open_stream(camera_id, request, Some((fps, kbps, uplink)))?;
        let video = VideoStream {
            units: units_rx,
            refused: refused_rx,
            control: VideoControl {
                owner: self.clone(),
                id,
            },
        };
        Ok((frames, video))
    }
}

/// The video fields of a `stream` event, which an app without the mode never gets.
pub(super) fn describe(stream: &mut Value, (fps, kbps): (u8, u32)) {
    stream["video"] = MODE.into();
    stream["fps"] = fps.into();
    stream["kbps"] = kbps.into();
}

/// The data of a `stream_video` event: a rate, or a keyframe when none is given.
pub(super) fn asked(id: &str, fps: Option<u8>) -> Value {
    match fps {
        Some(fps) => json!({ "fps": fps, "streamId": id }),
        None => json!({ "keyframe": true, "streamId": id }),
    }
}

/// The `h264` word on an attach, or none for an app without the mode.
pub(super) fn offered(headers: &HeaderMap) -> bool {
    wire::header(headers, VIDEO) == Some(MODE)
}

pub(super) fn is_batch(headers: &HeaderMap) -> bool {
    wire::header(headers, "content-type") == Some(CONTENT_TYPE)
}

/// Where a batch goes: its byte limit and the slot that keeps uploads single.
pub(super) fn slot(session: &Session) -> Option<(usize, Arc<tokio::sync::Mutex<()>>)> {
    let uplink = session.stream.as_ref()?.video.as_ref()?;
    Some((MAX_BATCH_BYTES, uplink.upload.clone()))
}

/// The first unit's number and the units of a batch whose proof holds.
pub(super) fn verified(
    key: &[u8; 32],
    nonce: &str,
    proof: &[u8; 32],
    id: &str,
    headers: &HeaderMap,
    bytes: &[u8],
) -> Result<Vec<VideoUnit>, StatusCode> {
    let seq = wire::header(headers, super::stream::SEQ).ok_or(StatusCode::BAD_REQUEST)?;
    let digest = hex::encode(Sha256::digest(bytes));
    if !wire::verify(key, nonce, proof, &["video", id, seq, CONTENT_TYPE, &digest]) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    wire::decimal::<u64>(seq)
        .and_then(|first| parse(first, bytes))
        .ok_or(StatusCode::BAD_REQUEST)
}

fn parse(first: u64, mut bytes: &[u8]) -> Option<Vec<VideoUnit>> {
    let mut units = Vec::new();
    while !bytes.is_empty() {
        let (header, rest) = bytes.split_first_chunk::<UNIT_HEADER>()?;
        let (length, header) = header.split_first_chunk::<4>()?;
        let (flags, micros) = header.split_first()?;
        let length = usize::try_from(u32::from_be_bytes(*length)).ok()?;
        let data = rest.get(..length)?;
        let annex_b = data.starts_with(&[0, 0, 1]) || data.starts_with(&[0, 0, 0, 1]);
        if units.len() == MAX_BATCH_UNITS || length > MAX_UNIT_BYTES || !annex_b || *flags > KEYFRAME {
            return None;
        }
        let micros = u64::from_be_bytes(micros.try_into().ok()?);
        units.push(VideoUnit {
            seq: first.checked_add(u64::try_from(units.len()).ok()?)?,
            data: data.to_vec(),
            keyframe: *flags == KEYFRAME,
            captured_at: SystemTime::UNIX_EPOCH.checked_add(Duration::from_micros(micros))?,
        });
        bytes = rest.get(length..)?;
    }
    (!units.is_empty()).then_some(units)
}

/// Queue a batch. A lost unit, on the way or in a full queue, is followed by
/// one request for a keyframe and by nothing older than it.
pub(super) fn accept(session: &mut Session, units: Vec<VideoUnit>) -> Result<StatusCode, StatusCode> {
    let active = session.stream.as_mut().ok_or(StatusCode::CONFLICT)?;
    let uplink = active.video.as_mut().ok_or(StatusCode::CONFLICT)?;
    if units.first().is_none_or(|unit| unit.seq < uplink.next) {
        return Err(StatusCode::CONFLICT);
    }
    let mut lost = false;
    for unit in units {
        if unit.seq != uplink.next {
            lost |= uplink.intact;
            uplink.intact = false;
        }
        uplink.next = unit.seq.saturating_add(1);
        if !unit.keyframe && !uplink.intact {
            continue;
        }
        uplink.intact = uplink.units.try_send(unit).is_ok();
        uplink.asked &= !uplink.intact;
        lost |= !uplink.intact;
    }
    if lost && !uplink.intact && !std::mem::replace(&mut uplink.asked, true) {
        let id = active.id.clone();
        ask(session, &id, None);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// The app's report that it goes on without video, or none for another body.
pub(super) fn refusal(bytes: &[u8]) -> Option<&'static str> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Report {
        video: Word,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Word {
        NoEncoder,
        Session,
        Encoder,
    }
    Some(match serde_json::from_slice::<Report>(bytes).ok()?.video {
        Word::NoEncoder => "no_encoder",
        Word::Session => "session",
        Word::Encoder => "encoder",
    })
}

impl Uplink {
    /// Publish the refusal; the stream's JPEG frames go on.
    pub(super) fn refuse(&self, word: &'static str) {
        self.refused.send_replace(Some(word));
    }
}

#[cfg(test)]
#[path = "video_tests.rs"]
mod tests;
