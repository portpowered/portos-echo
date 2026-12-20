//! The view's task: in each open run of the call, a camera stream whose
//! newest frame goes out once a second (`pace`), with old frames deleted
//! (`policy`). A camera end (the app's session detached, the feed ended, the
//! shutter, a refused start) does not end the view (owner, 2026-12-08): it
//! waits a bounded, doubling backoff and starts the stream again, until the
//! run or the call ends. Only the call's end, a failed `oai-events` send, no
//! camera path or no budget end the view for the call.
use super::{Look, MAX_STREAM, latest::Latest, pace::Pace, policy, policy::Policy};
use crate::{
    bridge_endpoint::camera_stream::{FrameBus, FrameRequest, FrameSource, FrameSub, StreamEnd},
    bridge_trace::Trace,
};
use echo_config::VisionConfig;
use echo_media::{Error as MediaError, EventChannel};
use serde_json::json;
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{oneshot, watch},
    time::{Instant, sleep_until},
};

/// The first wait after a camera end, doubled after each start that sent no
/// frame, up to `RETRY_MAX`: a short blip resumes within a second, and a
/// long outage costs one refused start every two seconds.
const RETRY_FIRST: Duration = Duration::from_millis(250);
const RETRY_MAX: Duration = Duration::from_secs(2);

/// Why a stream stopped.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stop {
    Call,
    Run,
    /// The `oai-events` channel failed: the call is going.
    Send,
    Camera(StreamEnd),
}

impl Stop {
    fn reason(self) -> &'static str {
        match self {
            Self::Call => "call_ended",
            Self::Run => "run_ended",
            Self::Send => "send_failed",
            Self::Camera(end) => end.reason(),
        }
    }
}

pub(super) struct View {
    pub(super) config: VisionConfig,
    pub(super) events: Arc<dyn EventChannel>,
    pub(super) look: watch::Receiver<Look>,
    pub(super) trace: Option<Trace>,
    pub(super) shown: watch::Sender<bool>,
    pub(super) sends: Sends,
    /// The newest frame sent, on disk; removed when the stream stops for the
    /// shutter, the run or the call. A camera blip keeps it: the hand-off's
    /// own freshness check bounds its age.
    pub(super) latest: Latest,
}

/// One stream's `oai-events` sends: how long each took to queue, how many
/// found the send buffer full, and the most it held just after one.
#[derive(Default)]
pub(super) struct Sends {
    count: u32,
    full: u32,
    frames: u32,
    total: Duration,
    max: Duration,
}

impl Sends {
    fn took(&mut self, took: Duration, queued: bool) {
        self.count += 1;
        self.full += u32::from(!queued);
        self.total += took;
        self.max = self.max.max(took);
    }

    fn fields(&self, buffered_max: usize) -> serde_json::Value {
        let ms = |took: Duration| (took.as_secs_f64() * 10_000.0).round() / 10.0;
        json!({"count": self.count, "full": self.full, "total_ms": ms(self.total), "max_ms": ms(self.max),
            "buffered_max": buffered_max})
    }
}

/// A camera outage within one run: its first reason, since when, and how
/// many waits it took so far.
struct Outage {
    reason: &'static str,
    since: Instant,
    attempts: u32,
}

impl View {
    pub(super) async fn run(mut self, source: Arc<dyn FrameSource>, mut stopped: oneshot::Receiver<()>) {
        let max_message = self.events.max_message();
        let max_bytes = policy::budget(self.config.max_frame_bytes, max_message);
        if max_bytes < policy::MIN_FRAME_BYTES {
            return self.note("vision.stream_stopped", json!({"reason": "budget"}));
        }
        let request = FrameRequest {
            look: false,
            look_hz: None,
            frames: true,
            interval: self.config.interval,
            max_bytes,
            max_duration: MAX_STREAM,
        };
        let bus = FrameBus::new(source, request);
        let mut policy = Policy::new(self.config.keep_frames, max_message);
        // Each run streams anew, however the last run's stream ended.
        while self.opened(&mut stopped).await {
            if !self.stream_run(&bus, request, &mut policy, &mut stopped).await {
                return;
            }
        }
    }

    /// Wait for a run to open; false once the call ends first.
    async fn opened(&mut self, stopped: &mut oneshot::Receiver<()>) -> bool {
        loop {
            if *self.look.borrow_and_update() != Look::Idle {
                return true;
            }
            tokio::select! {
                biased;
                _ = &mut *stopped => return false,
                changed = self.look.changed() => if changed.is_err() {
                    return false;
                },
            }
        }
    }

    /// Stream through one run, starting the stream again after each camera
    /// end; true once the run ended, false once the view ends for the call.
    async fn stream_run(
        &mut self,
        bus: &FrameBus,
        request: FrameRequest,
        policy: &mut Policy,
        stopped: &mut oneshot::Receiver<()>,
    ) -> bool {
        let mut outage: Option<Outage> = None;
        let mut delay = RETRY_FIRST;
        loop {
            let stop = match bus.subscribe(request.interval) {
                Ok(feed) => {
                    self.started(outage.take(), request);
                    let (stop, sent) = self.stream(feed, policy, stopped).await;
                    delay = if sent { RETRY_FIRST } else { delay };
                    stop
                }
                Err(end) => {
                    if outage.is_none() {
                        self.note("vision.stream_stopped", json!({"reason": end.reason()}));
                    }
                    Stop::Camera(end)
                }
            };
            match stop {
                Stop::Run => return self.cleared(true),
                Stop::Call => return false,
                Stop::Send | Stop::Camera(StreamEnd::Unsupported) => return self.cleared(false),
                Stop::Camera(StreamEnd::Shuttered | StreamEnd::Muted) => self.latest.remove(),
                Stop::Camera(_) => {}
            }
            let now = Instant::now();
            let outage = outage.get_or_insert(Outage {
                reason: stop.reason(),
                since: now,
                attempts: 0,
            });
            outage.attempts += 1;
            match self.wait(now + delay, stopped).await {
                Some(true) => {}
                Some(false) => return self.cleared(true),
                None => return false,
            }
            delay = (delay * 2).min(RETRY_MAX);
        }
    }

    fn cleared(&self, run: bool) -> bool {
        self.latest.remove();
        run
    }

    /// Trace a stream's start: the run's first, or one resumed after an outage.
    fn started(&mut self, outage: Option<Outage>, request: FrameRequest) {
        match outage {
            None => {
                let interval_ms = u64::try_from(request.interval.as_millis()).unwrap_or(u64::MAX);
                let fields = json!({"interval_ms": interval_ms, "max_bytes": request.max_bytes,
                    "max_message": self.events.max_message()});
                self.note("vision.stream_started", fields);
            }
            Some(outage) => {
                let waited_ms = u64::try_from(outage.since.elapsed().as_millis()).unwrap_or(u64::MAX);
                let fields = json!({"after": outage.reason, "attempts": outage.attempts, "waited_ms": waited_ms});
                self.note("vision.stream_resumed", fields);
            }
        }
    }

    /// Run one stream until it stops, and trace its end; whether it sent a frame.
    async fn stream(
        &mut self,
        feed: FrameSub,
        policy: &mut Policy,
        stopped: &mut oneshot::Receiver<()>,
    ) -> (Stop, bool) {
        policy.restart();
        self.sends = Sends::default();
        let _ = self.events.buffered_high();
        let stop = self.send(feed, policy, stopped).await;
        let sends = self.sends.fields(self.events.buffered_high());
        self.note(
            "vision.stream_stopped",
            json!({ "reason": stop.reason(), "sends": sends }),
        );
        (stop, self.sends.frames > 0)
    }

    /// Wait until `until` before the next start: `Some(true)` to start again,
    /// `Some(false)` once the run ended first, `None` once the call did.
    async fn wait(&mut self, until: Instant, stopped: &mut oneshot::Receiver<()>) -> Option<bool> {
        let mut look_open = true;
        loop {
            if *self.look.borrow_and_update() == Look::Idle {
                return Some(false);
            }
            tokio::select! {
                biased;
                _ = &mut *stopped => return None,
                changed = self.look.changed(), if look_open => look_open = changed.is_ok(),
                () = sleep_until(until) => return Some(true),
            }
        }
    }

    /// Send the newest frame once a second until the stream, the channel, the
    /// run or the call ends; then the feed drops and the app stops.
    async fn send(&mut self, mut feed: FrameSub, policy: &mut Policy, stopped: &mut oneshot::Receiver<()>) -> Stop {
        let mut look = *self.look.borrow_and_update();
        if look == Look::Idle {
            return Stop::Run;
        }
        let mut pace = Pace::new(self.config.interval, Instant::now(), look);
        let mut look_open = true;
        let mut revision = None;
        loop {
            let wants_frame = pace.wants_frame();
            tokio::select! {
                biased;
                _ = &mut *stopped => return Stop::Call,
                result = frame_ready(&mut feed, wants_frame) => {
                    if let Err(end) = result {
                        return Stop::Camera(end);
                    }
                    pace.frame(Instant::now());
                }
                changed = self.look.changed(), if look_open => {
                    look_open = changed.is_ok();
                    let was = std::mem::replace(&mut look, *self.look.borrow_and_update());
                    if look == Look::Idle {
                        return Stop::Run;
                    }
                    pace.look(was, look, Instant::now());
                }
                () = sleep_until(pace.next()) => {
                    if pace.tick(Instant::now()) {
                        match self.tick(policy, &mut feed, &mut revision).await {
                            Ok(sent) => pace.sent(sent),
                            Err(stop) => return stop,
                        }
                    }
                }
            }
        }
    }

    /// Delete what fell out of the window, then send the newest frame if new;
    /// whether it went.
    async fn tick(
        &mut self,
        policy: &mut Policy,
        feed: &mut FrameSub,
        revision: &mut Option<u64>,
    ) -> Result<bool, Stop> {
        self.prune(policy).await?;
        let Some((frame, current)) = feed.latest().map_err(Stop::Camera)? else {
            return Ok(false);
        };
        if revision.replace(current).is_some_and(|previous| previous != current) {
            policy.restart();
        }
        if frame.jpeg.len() > policy::budget(self.config.max_frame_bytes, self.events.max_message()) {
            return Ok(false);
        }
        let Ok(item) = policy.item(&frame) else {
            return Ok(false);
        };
        if !feed.still_latest(&frame).map_err(Stop::Camera)? {
            return Ok(false);
        }
        if !feed.until_end(self.deliver(item)).await.map_err(Stop::Camera)?? {
            return Ok(false);
        }
        let fields = json!({"seq": frame.seq, "bytes": frame.jpeg.len(), "width": frame.width, "height": frame.height});
        self.note("vision.frame_sent", fields);
        self.sends.frames += 1;
        self.shown.send_replace(true);
        // Every frame sent is the hand-off's newest frame.
        self.latest.write(&frame.jpeg);
        policy.sent(frame);
        // Prune at once so the conversation never bills more than `keep`.
        self.prune(policy).await?;
        Ok(true)
    }

    async fn prune(&mut self, policy: &mut Policy) -> Result<(), Stop> {
        while let Some(old) = policy.stale() {
            if !self.deliver(policy::delete(old)).await? {
                break;
            }
            policy.deleted();
            self.note("vision.frame_pruned", json!({ "seq": old }));
        }
        Ok(())
    }

    /// Whether the event was queued; a full send buffer or a channel not open
    /// yet skips this tick. Any other failure ends the view.
    async fn deliver(&mut self, event: String) -> Result<bool, Stop> {
        let started = Instant::now();
        let sent = self.events.send_event(event).await;
        self.sends.took(started.elapsed(), !matches!(sent, Ok(false)));
        match sent {
            Ok(queued) => Ok(queued),
            Err(MediaError::NotConnected) => Ok(false),
            Err(_) => Err(Stop::Send),
        }
    }

    fn note(&self, event: &'static str, fields: serde_json::Value) {
        if let Some(trace) = &self.trace {
            let _ = trace.clone().record(event, None, fields);
        }
    }
}

async fn frame_ready(feed: &mut FrameSub, wants_frame: bool) -> Result<(), StreamEnd> {
    if wants_frame {
        feed.recv().await.map(|_| ()).ok_or_else(|| feed.end_reason())
    } else {
        Err(feed.wait_end().await)
    }
}
