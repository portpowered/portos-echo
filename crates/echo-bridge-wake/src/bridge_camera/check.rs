//! The camera self-check: one still under the snapshot's own rules and a short
//! stream from the shared frame bus, answered as the shutter state, the camera
//! the app opened, sizes and timings. Every image is dropped as it arrives; the
//! report holds numbers and fixed words only. `echo-setup doctor` reads it
//! through the paired screen route (`echo_screen_server::CameraCheck`).
use super::{
    CAPTURE_WINDOW, Camera, CameraSource, MUTED, Shutter,
    stream::{FrameBus, FrameRequest, StreamEnd},
};
use echo_screen_server::CameraDescription;
use serde::Serialize;
use std::{sync::Arc, time::Duration};
use tokio::time::{Instant, sleep_until};

/// The stream's first frame came 0.7 to 1.3 s after the request on the Echo
/// Show 5 (baselines); two frames 500 ms apart fit well within this.
pub const STREAM_WINDOW: Duration = Duration::from_secs(5);
/// The longest the whole check runs on any board: the slowest still window,
/// then the stream's.
pub const CHECK_WINDOW: Duration = Duration::from_secs(CAPTURE_WINDOW.as_secs() + STREAM_WINDOW.as_secs());
const STREAM_INTERVAL: Duration = Duration::from_millis(500);
/// The same ceiling as the presence watch's stream: joining a running stream
/// takes the shorter of each bound, so the check must not shorten it. The
/// check ends its own stream by dropping its reader after two frames.
const STREAM_MAX_DURATION: Duration = Duration::from_secs(3600);
const STREAM_FRAMES: u32 = 2;
/// A step the check did not run, because an earlier reading already decided it.
const SKIPPED: &str = "SKIPPED";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// The still and the stream both delivered.
    Ok,
    /// The shutter is closed: the user's choice, so a soft verdict.
    Shuttered,
    /// The Echo is muted and its mute cuts the camera: soft, like the shutter.
    Muted,
    Failed,
    Timeout,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Report {
    pub version: u8,
    pub verdict: Verdict,
    /// A fixed word for any verdict but `ok`.
    pub reason: Option<&'static str>,
    /// `open`, `closed` or `unknown` (no readable shutter switch).
    pub shutter: &'static str,
    /// The camera the app opened, with the JPEG sizes it advertises; an app
    /// that does not say leaves it out.
    pub camera: Option<CameraDescription>,
    pub still: Still,
    pub stream: Stream,
}

/// The one still: its outcome code (`OK` or the snapshot refusal), the sent
/// size, the source size the app chose and the time it took.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Still {
    pub code: &'static str,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub jpeg_bytes: Option<usize>,
    pub source_width: Option<u32>,
    pub source_height: Option<u32>,
    pub ms: u64,
}

/// The stream: frames received, the first frame's size and its time.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Stream {
    pub code: &'static str,
    pub frames: u32,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub first_frame_ms: Option<u64>,
}

impl Camera {
    /// Run the self-check; `parked` refuses the camera as a parked bridge does.
    pub async fn check(&self, parked: bool) -> Report {
        let Some(source) = self.source.clone() else {
            return report(Shutter::Unknown, None, still_code("NOT_SUPPORTED"), skipped());
        };
        let shutter = *source.shutter().borrow();
        if self.mute.refuses() {
            return report(shutter, None, still_code(MUTED), skipped());
        }
        if shutter != Shutter::Open {
            return report(shutter, None, still_code(SKIPPED), skipped());
        }
        if parked {
            return report(shutter, None, still_code("CAMERA_BUSY"), skipped());
        }
        let (still, camera) = self.still(source.as_ref()).await;
        let stream = if matches!(still.code, "SHUTTERED" | MUTED) {
            skipped()
        } else {
            self.stream().await
        };
        report(shutter, camera, still, stream)
    }

    /// One still through the snapshot's capture, lock, shutter and reply
    /// checks; the encoded reply is dropped at once.
    async fn still(&self, source: &dyn CameraSource) -> (Still, Option<CameraDescription>) {
        let started = Instant::now();
        let deadline = started + self.window;
        let taken = if !source.available() {
            Err(super::camera_busy())
        } else if let Ok(_lock) = self.capture.try_lock() {
            super::capture(source, deadline, None)
                .await
                .and_then(|(sample, shutter)| super::check_commit(source, &shutter, deadline, None).map(|()| sample))
        } else {
            Err(super::camera_busy())
        };
        let ms = millis(started.elapsed());
        let sample = match taken {
            Ok(sample) => sample,
            Err(refused) => {
                return (
                    Still {
                        ms,
                        ..still_code(self.mute.recode(refused.code()))
                    },
                    None,
                );
            }
        };
        let report = sample.capture.clone();
        let mut still = Still {
            code: "OK",
            width: Some(sample.width),
            height: Some(sample.height),
            jpeg_bytes: Some(sample.jpeg.len()),
            source_width: report.as_ref().map(|report| report.source_width),
            source_height: report.as_ref().map(|report| report.source_height),
            ms,
        };
        // The same size, byte and clock bounds a snapshot reply must meet.
        if let Err(refused) = sample.encode() {
            still.code = refused.code();
        }
        (still, report.and_then(|report| report.camera))
    }

    /// Join or start the shared stream and wait for two frames.
    async fn stream(&self) -> Stream {
        let request = FrameRequest {
            interval: STREAM_INTERVAL,
            max_bytes: echo_contracts::endpoint::MAX_SNAPSHOT_BYTES,
            max_duration: STREAM_MAX_DURATION,
            look: false,
            look_hz: None,
            frames: true,
        };
        let started = Instant::now();
        let bus = FrameBus::new(Arc::new(self.clone()), request);
        let mut feed = match bus.subscribe(STREAM_INTERVAL) {
            Ok(feed) => feed,
            Err(end) => return stream_code(self.mute.recode(end_code(end))),
        };
        let mut stream = stream_code("TIMEOUT");
        let deadline = started + STREAM_WINDOW;
        while stream.frames < STREAM_FRAMES {
            let frame = tokio::select! {
                () = sleep_until(deadline) => break,
                frame = feed.recv() => frame,
            };
            let Some(frame) = frame else {
                stream.code = end_code(feed.end_reason());
                break;
            };
            if stream.frames == 0 {
                stream.width = Some(frame.width);
                stream.height = Some(frame.height);
                stream.first_frame_ms = Some(millis(started.elapsed()));
            }
            stream.frames += 1;
        }
        if stream.frames == STREAM_FRAMES {
            stream.code = "OK";
        }
        stream.code = self.mute.recode(stream.code);
        stream
    }
}

fn report(shutter: Shutter, camera: Option<CameraDescription>, still: Still, stream: Stream) -> Report {
    let (verdict, reason) = verdict(shutter, still.code, stream.code);
    Report {
        version: 1,
        verdict,
        reason,
        shutter: match shutter {
            Shutter::Open => "open",
            Shutter::Closed => "closed",
            Shutter::Unknown => "unknown",
        },
        camera,
        still,
        stream,
    }
}

/// The verdict and its reason from the shutter and the two outcome codes.
fn verdict(shutter: Shutter, still: &str, stream: &str) -> (Verdict, Option<&'static str>) {
    if still == MUTED || stream == MUTED {
        return (Verdict::Muted, Some("muted"));
    }
    if shutter == Shutter::Closed || still == "SHUTTERED" || stream == "SHUTTERED" {
        return (Verdict::Shuttered, Some("shutter_closed"));
    }
    match (shutter, still, stream) {
        (Shutter::Unknown, "NOT_SUPPORTED", _) => (Verdict::Failed, Some("no_camera")),
        (Shutter::Unknown, ..) => (Verdict::Failed, Some("shutter_unreadable")),
        (_, "OK", "OK") => (Verdict::Ok, None),
        (_, "TIMEOUT", _) => (Verdict::Timeout, Some("still_timeout")),
        (_, "CAMERA_BUSY", _) => (Verdict::Failed, Some("camera_busy")),
        (_, "OK", "TIMEOUT") => (Verdict::Timeout, Some("stream_timeout")),
        (_, "OK", _) => (Verdict::Failed, Some("stream_failed")),
        _ => (Verdict::Failed, Some("still_failed")),
    }
}

fn end_code(end: StreamEnd) -> &'static str {
    match end {
        StreamEnd::Unsupported => "NOT_SUPPORTED",
        StreamEnd::Unavailable => "CAMERA_BUSY",
        StreamEnd::Shuttered => "SHUTTERED",
        StreamEnd::Muted => MUTED,
        StreamEnd::Camera => "CAMERA_ERROR",
        StreamEnd::Expired => "TIMEOUT",
    }
}

fn still_code(code: &'static str) -> Still {
    Still {
        code,
        ..Still::default()
    }
}

fn stream_code(code: &'static str) -> Stream {
    Stream {
        code,
        ..Stream::default()
    }
}

fn skipped() -> Stream {
    stream_code(SKIPPED)
}

fn millis(elapsed: Duration) -> u64 {
    u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
