//! One camera subscription on the call's track: units in order, a keyframe
//! first and after every gap, and fewer frames when the track falls behind.
use super::{Look, Stop, Uplink, notice::Camera, still};
use crate::{
    bridge_camera::video::{VideoEnd, VideoSub, VideoUnit},
    bridge_endpoint::camera_stream::FrameSub,
};
use echo_media::{AccessUnit, Error as MediaError, VideoChannel, VideoSent};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};
use tokio::{
    sync::oneshot,
    time::{Instant, sleep_until},
};

/// While units wait for a keyframe, the encoder is asked again this often.
const ASK_AGAIN: Duration = Duration::from_secs(1);

/// What one subscription sent, for its last trace row.
#[derive(Default)]
struct Counts {
    units: u64,
    keyframes: u64,
    bytes: u64,
    /// Units left out: before a keyframe, or refused by the track.
    skipped: u64,
    /// Units the track's full queue lost.
    dropped: u64,
    first: Option<Duration>,
}

pub(super) struct Film {
    /// Dropped before the camera: the last JPEG reader would have the bus start
    /// the camera again for it alone, only to stop it.
    stills: Option<FrameSub>,
    camera: VideoSub,
    video: Arc<dyn VideoChannel>,
    /// Only a keyframe may go next, asked for at this time.
    gap: bool,
    asked: Option<Instant>,
    began: Instant,
    counts: Counts,
}

impl Film {
    pub(super) fn new(camera: VideoSub, video: Arc<dyn VideoChannel>, stills: Option<FrameSub>) -> Self {
        Self {
            stills,
            camera,
            video,
            gap: true,
            asked: None,
            began: Instant::now(),
            counts: Counts::default(),
        }
    }

    pub(super) fn sent(&self) -> bool {
        self.counts.units > 0
    }

    /// Stop the track, then let the camera go; the trace row's fields.
    pub(super) fn finish(self, reason: &'static str) -> Value {
        self.video.stop();
        let ms = |time: Duration| u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
        let counts = &self.counts;
        json!({"reason": reason, "units": counts.units, "keyframes": counts.keyframes, "bytes": counts.bytes,
            "skipped": counts.skipped, "dropped": counts.dropped, "first_ms": counts.first.map(ms),
            "ms": ms(self.began.elapsed())})
    }

    /// Send one unit, unless the camera ended while it waited; none when it
    /// was left out before the track.
    pub(super) fn send(&mut self, unit: VideoUnit) -> Result<Option<VideoSent>, Stop> {
        if self.gap && !unit.keyframe {
            self.skip();
            return Ok(None);
        }
        let (keyframe, bytes) = (unit.keyframe, unit.data.len());
        let unit = AccessUnit {
            data: unit.data,
            captured: unit.captured_at.duration_since(UNIX_EPOCH).unwrap_or_default(),
            keyframe,
        };
        if let Some(end) = self.camera.ended() {
            return Err(end.into());
        }
        let sent = match self.video.send_unit(unit) {
            Ok(sent) => sent,
            // Accepted, but the connection is not up yet.
            Err(MediaError::NotConnected) => VideoSent {
                queued: false,
                dropped: 0,
            },
            Err(_) => return Err(Stop::Send),
        };
        self.gap = !sent.queued;
        self.counts.dropped += u64::try_from(sent.dropped).unwrap_or(u64::MAX);
        if sent.queued {
            self.asked = None;
            self.counts.units += 1;
            self.counts.keyframes += u64::from(keyframe);
            self.counts.bytes += u64::try_from(bytes).unwrap_or(u64::MAX);
            self.counts.first.get_or_insert(self.began.elapsed());
        } else {
            self.skip();
        }
        Ok(Some(sent))
    }

    /// A unit was left out: ask for the keyframe that ends the gap.
    fn skip(&mut self) {
        self.counts.skipped += 1;
        let now = Instant::now();
        if self.asked.is_none_or(|asked| now >= asked + ASK_AGAIN) && self.camera.request_keyframe() {
            self.asked = Some(now);
        }
    }
}

impl Uplink {
    /// Send the camera's units until the camera, the peer, the run or the call ends.
    pub(super) async fn film(&mut self, film: &mut Film, stopped: &mut oneshot::Receiver<()>) -> Stop {
        // A new stream starts at the configured rate.
        if self.rate.lowered() {
            let _ = film.camera.request_rate(self.rate.now());
        }
        let mut wanted = film.video.keyframe_wanted();
        loop {
            if *self.look.borrow_and_update() == Look::Idle {
                return Stop::Run;
            }
            tokio::select! {
                biased;
                _ = &mut *stopped => return Stop::Call,
                changed = self.look.changed() => if changed.is_err() {
                    return Stop::Call;
                },
                more = &mut wanted => {
                    if !more {
                        return Stop::Send;
                    }
                    let _ = film.camera.request_keyframe();
                    wanted = film.video.keyframe_wanted();
                }
                // Its end is the video's too, which says so itself.
                _ = still(&mut film.stills, &self.latest) => {}
                () = sleep_until(self.rate.due()), if self.rate.lowered() => self.faster(film),
                unit = film.camera.recv() => if let Err(stop) = self.unit(film, unit).await {
                    return stop;
                },
            }
        }
    }

    async fn unit(&mut self, film: &mut Film, unit: Result<VideoUnit, VideoEnd>) -> Result<(), Stop> {
        let Some(sent) = film.send(unit?)? else {
            return Ok(());
        };
        if sent.dropped > 0 {
            self.slower(film);
        }
        if sent.queued {
            self.notice.tell(Camera::On).await;
        }
        Ok(())
    }

    /// The track's queue overflowed: one step down, and a new quiet spell.
    fn slower(&mut self, film: &Film) {
        self.rate.restart(Instant::now());
        self.step(film, self.rate.lower(), "overflow");
    }

    fn faster(&mut self, film: &Film) {
        self.rate.restart(Instant::now());
        self.step(film, self.rate.higher(), "quiet");
    }

    fn step(&mut self, film: &Film, fps: Option<u8>, why: &'static str) {
        let Some(fps) = fps.filter(|fps| film.camera.request_rate(*fps)) else {
            return;
        };
        self.rate.set(fps);
        self.note("vision.video_rate", json!({"fps": fps, "why": why}));
    }
}
