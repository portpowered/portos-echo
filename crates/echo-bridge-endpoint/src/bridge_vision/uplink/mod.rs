//! The Live API call's camera view: the camera's own H.264 on the call's video
//! track, in each open run of the call.
//!
//! The camera starts only once the server took the track. A track it rejected,
//! or a camera that has no video, leaves the call on voice alone: one trace row
//! says why, the voice is told once, and the call does not try again. Any other
//! camera end stops the track at once and waits a bounded, doubling backoff, as
//! the image view does (`view`).
//!
//! No unit goes out after its camera ended: the shutter and the mute are read
//! again just before each send, and an end empties the track's queue before the
//! voice hears of it. One JPEG a second runs beside the video for hand-offs
//! (`latest`), also when there is no video. A unit never reaches a trace: only
//! counts, sizes and times do.
mod film;
mod notice;
mod rate;

use super::{
    Look, MAX_STREAM, Vision,
    latest::Latest,
    view::{RETRY_FIRST, RETRY_MAX, opened, wait},
};
use crate::{
    bridge_camera::video::{VideoEnd, VideoRequest},
    bridge_endpoint::{
        OwnCamera,
        camera_stream::{FrameBus, FrameRequest, FrameSource, FrameSub, StreamEnd},
    },
    bridge_trace::Trace,
};
use echo_config::VisionConfig;
use echo_media::{EventChannel, VideoChannel, VideoState};
use film::Film;
use notice::{Camera, Notice};
use rate::Rate;
use serde_json::json;
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{oneshot, watch},
    time::Instant,
};

/// How often the hand-offs' newest JPEG is taken: the bus gives no more beside video.
const STILL: Duration = Duration::from_secs(1);

/// The parts of a call's peer its camera view sends on. A peer replaced before
/// it connected brings new ones.
#[derive(Clone, Default)]
pub struct CallMedia {
    pub video: Option<Arc<dyn VideoChannel>>,
    pub events: Option<Arc<dyn EventChannel>>,
}

/// Why the camera stopped, or did not start.
enum Stop {
    Call,
    Run,
    /// The peer failed: the call is going.
    Send,
    /// The server has not answered the offer yet.
    Unanswered,
    Camera(StreamEnd),
    /// This call gets no video, for this fixed reason.
    NoVideo(&'static str),
}

impl Stop {
    fn reason(&self) -> &'static str {
        match self {
            Self::Call => "call_ended",
            Self::Run => "run_ended",
            Self::Send => "send_failed",
            Self::Unanswered => "unanswered",
            Self::Camera(end) => end.reason(),
            Self::NoVideo(reason) => reason,
        }
    }
}

impl From<VideoEnd> for Stop {
    fn from(end: VideoEnd) -> Self {
        match end {
            VideoEnd::Stopped(end) => Self::Camera(end),
            VideoEnd::Unsupported(_) => Self::NoVideo(end.reason()),
        }
    }
}

/// Start the camera view of a Live API call when the camera may stream into it.
#[must_use]
pub fn start(own: Option<&OwnCamera>, media: watch::Receiver<CallMedia>, trace: Option<Trace>) -> Option<Vision> {
    let (source, config) = own?.vision()?;
    let look = super::LOOK.try_with(watch::Sender::subscribe).ok()?;
    let latest = Latest::new(super::latest::path());
    Some(spawn(source, config, (media, look), trace, latest))
}

fn spawn(
    source: Arc<dyn FrameSource>,
    config: VisionConfig,
    (media, look): (watch::Receiver<CallMedia>, watch::Receiver<Look>),
    trace: Option<Trace>,
    latest: Latest,
) -> Vision {
    let (stop, stopped) = oneshot::channel();
    let uplink = Uplink {
        rate: Rate::new(config.video_fps, Instant::now()),
        notice: Notice::new(media.clone()),
        config,
        media,
        look,
        trace,
        latest,
        refused: false,
        away: false,
    };
    Vision {
        stop: Some(stop),
        task: Some(tokio::spawn(uplink.run(source, stopped))),
        shown: watch::channel(false).1,
        reply: None,
    }
}

struct Uplink {
    config: VisionConfig,
    media: watch::Receiver<CallMedia>,
    look: watch::Receiver<Look>,
    trace: Option<Trace>,
    latest: Latest,
    rate: Rate,
    notice: Notice,
    /// This call gets no video: its runs keep only the hand-offs' JPEG.
    refused: bool,
    /// The camera's end is traced, and it has not started since.
    away: bool,
}

impl Uplink {
    async fn run(mut self, source: Arc<dyn FrameSource>, mut stopped: oneshot::Receiver<()>) {
        let request = FrameRequest {
            look: false,
            look_hz: None,
            frames: true,
            interval: STILL,
            max_bytes: self.config.max_frame_bytes,
            max_duration: MAX_STREAM,
        };
        let bus = FrameBus::new(source, request);
        while opened(&mut self.look, &mut stopped).await {
            if !self.stream_run(&bus, &mut stopped).await {
                return;
            }
        }
    }

    /// Stream through one run; true once the run ended, false once the view
    /// ends for the call.
    async fn stream_run(&mut self, bus: &FrameBus, stopped: &mut oneshot::Receiver<()>) -> bool {
        let mut delay = RETRY_FIRST;
        loop {
            let (stop, sent) = self.stream(bus, stopped).await;
            if sent {
                (delay, self.away) = (RETRY_FIRST, false);
            }
            match stop {
                Stop::Call | Stop::Send => return false,
                Stop::Run => {
                    self.rest().await;
                    return true;
                }
                Stop::NoVideo(reason) => {
                    self.refuse(reason).await;
                    continue;
                }
                Stop::Camera(StreamEnd::Unsupported) => {
                    self.refuse(stop.reason()).await;
                    return false;
                }
                // The app ends each stream after its longest time.
                Stop::Camera(StreamEnd::Expired) if sent => continue,
                Stop::Camera(end) => self.camera_ended(end).await,
                Stop::Unanswered => delay = RETRY_FIRST,
            }
            match wait(&mut self.look, Instant::now() + delay, stopped).await {
                Some(true) => {}
                Some(false) => {
                    self.rest().await;
                    return true;
                }
                None => return false,
            }
            delay = (delay * 2).min(RETRY_MAX);
        }
    }

    /// One camera stream until it stops, with whether it sent anything.
    async fn stream(&mut self, bus: &FrameBus, stopped: &mut oneshot::Receiver<()>) -> (Stop, bool) {
        if self.refused {
            return self.stills(bus, stopped).await;
        }
        let Some(video) = self.media.borrow_and_update().video.clone() else {
            return (Stop::NoVideo("video_not_offered"), false);
        };
        match video.state() {
            VideoState::Offered => return (Stop::Unanswered, false),
            VideoState::Rejected => return (Stop::NoVideo("video_rejected"), false),
            VideoState::Accepted => {}
        }
        let request = VideoRequest {
            max_fps: self.config.video_fps,
            kbps: self.config.video_kbps,
        };
        let camera = match bus.subscribe_video(request) {
            Ok(camera) => camera,
            Err(end) => return (end.into(), false),
        };
        self.note(
            "vision.video_started",
            json!({"fps": request.max_fps, "kbps": request.kbps}),
        );
        let mut film = Film::new(camera, video, bus.subscribe(STILL).ok());
        let stop = self.film(&mut film, stopped).await;
        // The queue is emptied and the camera let go before anyone hears of it.
        let sent = film.sent();
        let fields = film.finish(stop.reason());
        self.note("vision.video_stopped", fields);
        (stop, sent)
    }

    /// The hand-offs' JPEG alone, for a call without video.
    async fn stills(&mut self, bus: &FrameBus, stopped: &mut oneshot::Receiver<()>) -> (Stop, bool) {
        let mut stills = match bus.subscribe(STILL) {
            Ok(stills) => Some(stills),
            Err(end) => return (Stop::Camera(end), false),
        };
        let mut sent = false;
        loop {
            if *self.look.borrow_and_update() == Look::Idle {
                return (Stop::Run, sent);
            }
            tokio::select! {
                biased;
                _ = &mut *stopped => return (Stop::Call, sent),
                changed = self.look.changed() => if changed.is_err() {
                    return (Stop::Call, sent);
                },
                end = still(&mut stills, &self.latest) => {
                    if let Some(end) = end {
                        return (Stop::Camera(end), sent);
                    }
                    sent = true;
                    self.notice.retry().await;
                }
            }
        }
    }

    /// The run ended: the camera rests until the next one.
    async fn rest(&mut self) {
        self.latest.remove();
        if self.notice.now() == Camera::On {
            self.notice.tell(Camera::Resting).await;
        }
    }

    async fn camera_ended(&mut self, end: StreamEnd) {
        if matches!(end, StreamEnd::Shuttered | StreamEnd::Muted) {
            self.latest.remove();
        }
        if !std::mem::replace(&mut self.away, true) {
            self.note("vision.camera_away", json!({"reason": end.reason()}));
        }
        self.notice.tell(end.into()).await;
    }

    /// The call goes on without video, for good.
    async fn refuse(&mut self, reason: &'static str) {
        self.refused = true;
        self.note("vision.video_unavailable", json!({ "reason": reason }));
        self.notice.tell(Camera::NoVideo).await;
    }

    fn note(&self, event: &'static str, fields: serde_json::Value) {
        if let Some(trace) = &self.trace {
            let _ = trace.clone().record(event, None, fields);
        }
    }
}

/// Keep the next JPEG as the hand-offs' newest; the end once there is none.
async fn still(stills: &mut Option<FrameSub>, latest: &Latest) -> Option<StreamEnd> {
    let Some(feed) = stills else {
        return std::future::pending().await;
    };
    if let Some(frame) = feed.recv().await {
        latest.write(&frame.jpeg);
        return None;
    }
    let end = feed.end_reason();
    *stills = None;
    Some(end)
}

#[cfg(test)]
mod tests;
