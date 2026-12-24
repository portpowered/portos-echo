//! The Echo's own camera as H.264, for a call's video track: a subscription on
//! the frame bus, beside the one JPEG a second the same app stream still gives.
//!
//! Units come in decodable order: after a lost one the next is a keyframe. A
//! closed shutter, a mute that cuts the camera or the stream's end stops them
//! before it is reported, so none is read after its reason. Units are never
//! traced: only their number, size and time may be.
use super::{
    CaptureError,
    stream::{FrameBus, FrameRequest, RawStream, StreamEnd},
};
use std::{
    future::poll_fn,
    sync::Arc,
    task::{Context, Poll},
    time::{Duration, SystemTime},
};
use tokio::sync::watch;

/// The stream's JPEG rate while video runs: the newest frame serves hand-offs
/// and `latest.jpg` only. A bus reader that joins gets this rate too, so it
/// cannot restart the video.
pub(super) const JPEG_INTERVAL: Duration = Duration::from_secs(1);

/// The encoder's settings: the highest rate (1 to 30 frames a second) and the
/// constant bitrate (100 to 4000 kbit/s). The size is the camera's 4:3 preview,
/// at most 640x480.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VideoRequest {
    pub max_fps: u8,
    pub kbps: u32,
}

/// One access unit in Annex-B form. A keyframe starts with its SPS and PPS.
#[derive(Debug, Eq, PartialEq)]
pub struct VideoUnit {
    /// The unit's number in its stream; a gap is lost units.
    pub seq: u64,
    pub data: Vec<u8>,
    pub keyframe: bool,
    /// The camera's capture time; it rises strictly within a stream.
    pub captured_at: SystemTime,
}

/// Why there is no video although the camera may still give JPEG frames.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VideoUnsupported {
    /// The attached screen app is older than the `h264` stream mode.
    App,
    /// The board lists no hardware AVC encoder, or it refused its settings.
    NoEncoder,
    /// The camera refused a session with the encoder beside the JPEG reader.
    Session,
    /// The encoder failed, or gave nothing, while it ran.
    Encoder,
}

/// Why video did not start or stopped. Each has one fixed trace word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VideoEnd {
    /// The whole camera stream is over, or did not start.
    Stopped(StreamEnd),
    /// Only the video is: drop the subscription and use JPEG frames instead.
    Unsupported(VideoUnsupported),
}

impl VideoEnd {
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            Self::Stopped(end) => end.reason(),
            Self::Unsupported(VideoUnsupported::App) => "video_app_too_old",
            Self::Unsupported(VideoUnsupported::NoEncoder) => "video_no_encoder",
            Self::Unsupported(VideoUnsupported::Session) => "video_session_refused",
            Self::Unsupported(VideoUnsupported::Encoder) => "video_encoder_failed",
        }
    }

    /// The app's fixed refusal word.
    fn refused(word: &str) -> Self {
        Self::Unsupported(match word {
            "no_encoder" => VideoUnsupported::NoEncoder,
            "session" => VideoUnsupported::Session,
            _ => VideoUnsupported::Encoder,
        })
    }
}

/// Requests to the running encoder; each says whether it was queued for the app.
pub trait VideoLink: Send + Sync {
    fn keyframe(&self) -> bool;
    fn rate(&self, fps: u8) -> bool;
}

/// The next unit of the bounded queue, or none once the stream is gone.
pub type NextUnit = Box<dyn FnMut(&mut Context<'_>) -> Poll<Option<VideoUnit>> + Send + Sync>;

/// The native video beside its `RawStream`, whose guard stops both.
pub struct RawVideo {
    pub units: NextUnit,
    /// The app's refusal word, once it goes on with JPEG frames alone.
    pub refused: watch::Receiver<Option<&'static str>>,
    pub link: Arc<dyn VideoLink>,
}

/// The one video reader of a bus. Dropping it stops the video, and the app's
/// stream too when no JPEG reader is left.
pub struct VideoSub {
    bus: FrameBus,
    id: u64,
    updates: watch::Receiver<Option<StreamEnd>>,
    raw: RawVideo,
}

impl VideoSub {
    pub(super) fn new(bus: FrameBus, id: u64, updates: watch::Receiver<Option<StreamEnd>>, raw: RawVideo) -> Self {
        Self { bus, id, updates, raw }
    }

    /// The next unit, in order. Safe to cancel.
    ///
    /// # Errors
    /// Video stopped or is unsupported; every later call says so again, and
    /// units still queued are never handed out.
    pub async fn recv(&mut self) -> Result<VideoUnit, VideoEnd> {
        loop {
            if let Some(end) = self.ended() {
                return Err(end);
            }
            let unit = tokio::select! {
                biased;
                _ = self.updates.changed() => continue,
                _ = self.raw.refused.changed() => continue,
                unit = poll_fn(|cx| (self.raw.units)(cx)) => unit,
            };
            // The shutter may have closed since the check above.
            return match (self.ended(), unit) {
                (Some(end), _) => Err(end),
                (None, Some(unit)) => Ok(unit),
                (None, None) => Err(VideoEnd::Stopped(StreamEnd::Unavailable)),
            };
        }
    }

    /// Why the video is over, or none while it runs. It reads the shutter and
    /// the mute themselves, so check it again before sending a unit held back.
    #[must_use]
    pub fn ended(&self) -> Option<VideoEnd> {
        if let Some(end) = self.bus.ended(self.id, &self.updates) {
            return Some(VideoEnd::Stopped(end));
        }
        self.raw.refused.borrow().map(VideoEnd::refused)
    }

    /// Ask for a keyframe now, for a PLI or FIR. The app spaces them out.
    /// Whether the request was queued.
    #[must_use]
    pub fn request_keyframe(&self) -> bool {
        self.raw.link.keyframe()
    }

    /// Ask for at most `fps` frames a second (30, 15 or 5), up to `max_fps`.
    /// Whether the request was queued.
    #[must_use]
    pub fn request_rate(&self, fps: u8) -> bool {
        self.raw.link.rate(fps)
    }

    /// The same requests for another task, such as the track's RTCP reader.
    #[must_use]
    pub fn link(&self) -> Arc<dyn VideoLink> {
        self.raw.link.clone()
    }
}

impl Drop for VideoSub {
    fn drop(&mut self) {
        self.bus.leave(self.id);
    }
}

struct NativeLink<K, R>(K, R);

impl<K: Fn() -> bool + Send + Sync, R: Fn(u8) -> bool + Send + Sync> VideoLink for NativeLink<K, R> {
    fn keyframe(&self) -> bool {
        self.0()
    }

    fn rate(&self, fps: u8) -> bool {
        self.1(fps)
    }
}

/// Start the app's stream with video on the screen server's camera exchange.
///
/// # Errors
/// The app is not attached, streams already or refuses the request's bounds.
pub fn native(
    exchange: &echo_screen_server::Camera,
    camera_id: &str,
    frames: FrameRequest,
    video: VideoRequest,
) -> Result<(RawStream, RawVideo), CaptureError> {
    let (stream, mut video) = exchange.stream_with_video(camera_id, frames, video.max_fps, video.kbps)?;
    let (keyframe, rate) = (video.control.clone(), video.control.clone());
    let raw = RawVideo {
        units: Box::new(move |cx| {
            video.units.poll_recv(cx).map(|unit| {
                unit.map(|unit| VideoUnit {
                    seq: unit.seq,
                    data: unit.data,
                    keyframe: unit.keyframe,
                    captured_at: unit.captured_at,
                })
            })
        }),
        refused: video.refused.clone(),
        link: Arc::new(NativeLink(move || keyframe.keyframe(), move |fps| rate.rate(fps))),
    };
    Ok((RawStream::native(stream), raw))
}

#[cfg(test)]
mod tests;
