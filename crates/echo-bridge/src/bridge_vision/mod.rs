//! The realtime call's camera view: sampled JPEG frames sent as user image
//! items over the call's `oai-events` channel, with older frames deleted.
//!
//! The model bills every image still in the conversation on each reply, so
//! only the newest few stay. The camera streams only while a run of the call
//! is open: a call kept between wakes keeps no camera on and sends nothing.
//! A frame never reaches a trace: only its sequence, size and dimensions do.
//!
//! A text start's reply request waits for the view's first frame, so the
//! model sees the camera before it answers; at most `FIRST_FRAME_WAIT`.
//!
//! No frame follows the user's speech before the reply to it: from the end of
//! the speech until that reply is done the view sends nothing, so the newest
//! item a reply reads is the user's question, never a picture. Frames sent
//! while the user speaks go before the speech's item, and the first frame
//! after the reply goes at once.
//!
//! Each frame sent is also the newest frame on disk (`latest`), which every
//! hand-off to the runner carries, until the view stops.
mod latest;
mod policy;

use crate::{
    bridge_codex::{HeldReply, MediaCall},
    bridge_endpoint::{
        OwnCamera,
        camera_stream::{Frame, FrameFeed, FrameRequest, FrameSource},
    },
    bridge_trace::Trace,
};
use echo_config::VisionConfig;
use echo_media::{Error as MediaError, EventChannel};
use latest::Latest;
use policy::Policy;
use serde_json::json;
use std::{future::Future, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    sync::{oneshot, watch},
    task::JoinHandle,
    time::{Instant, sleep_until, timeout_at},
};

/// The app stops a stream by itself after this long; calls end well before.
const MAX_STREAM: Duration = Duration::from_secs(3_600);
/// The longest a text start's reply waits for the view's first frame. The
/// Echo's camera sent its first ~1.2 s after the reply was requested; a
/// camera that never sends one delays the reply by this much, no more.
const FIRST_FRAME_WAIT: Duration = Duration::from_secs(2);
/// The longest the view holds its frames for a reply to the user's speech; it
/// only bounds a reply whose end never came.
const ANSWER_WAIT: Duration = Duration::from_secs(10);

/// What a call's camera view follows: no run open, or the user quiet,
/// speaking or waiting for the reply to their speech in the open run.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Look {
    /// Between runs: no stream, so no camera.
    #[default]
    Idle,
    Listening,
    Speaking,
    /// The user's speech ended and its reply is not done: no frame may follow it.
    Answering,
}

tokio::task_local! {
    static LOOK: watch::Sender<Look>;
}

/// Run one call with the signal its camera view follows.
pub(crate) async fn speech_scope<F: Future>(call: F) -> F::Output {
    LOOK.scope(watch::channel(Look::Idle).0, call).await
}

/// The user started (`true`) or stopped speaking in the current call's run;
/// once they stopped, a reply to their speech is due.
pub(crate) fn speech(speaking: bool) {
    let look = if speaking { Look::Speaking } else { Look::Answering };
    set(|now| if now == Look::Idle { now } else { look });
}

/// The reply to the user's speech is done: the view sends frames again.
pub(crate) fn answered() {
    set(|now| if now == Look::Answering { Look::Listening } else { now });
}

#[cfg(test)]
pub(crate) fn look() -> Option<Look> {
    LOOK.try_with(|signal| *signal.borrow()).ok()
}

/// A run of the current call opened, or ended: the view streams only in a run.
pub(crate) fn run(open: bool) {
    set(|now| match (open, now) {
        (false, _) => Look::Idle,
        (true, Look::Idle) => Look::Listening,
        (true, look) => look,
    });
}

fn set(next: impl FnOnce(Look) -> Look) {
    let _ = LOOK.try_with(|signal| {
        signal.send_if_modified(|now| {
            let look = next(*now);
            std::mem::replace(now, look) != look
        })
    });
}

/// A running camera view; dropping it ends the stream as `call_ended`.
pub(crate) struct Vision {
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
    /// Whether the view has sent a frame; closed once it ended.
    shown: watch::Receiver<bool>,
    /// A held reply request waiting for the first frame; the call's end drops it.
    reply: Option<JoinHandle<()>>,
}

impl Drop for Vision {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(reply) = self.reply.take() {
            reply.abort();
        }
        // Detached: the view writes its last trace row and drops the feed by itself.
        drop(self.task.take());
    }
}

#[cfg(test)]
impl Vision {
    /// End the view as the call would and wait for its last trace row.
    pub(crate) async fn finish(mut self) {
        let task = self.task.take();
        drop(self);
        if let Some(task) = task {
            let _ = task.await;
        }
    }

    /// Wait for the view to end by itself; whether it ended cleanly.
    pub(crate) async fn ended(mut self) -> bool {
        match self.task.take() {
            Some(task) => task.await.is_ok(),
            None => false,
        }
    }
}

impl Vision {
    /// Send a held reply request once the view sent its first frame, ended
    /// without one, or `FIRST_FRAME_WAIT` passed; whichever is first.
    pub(crate) fn reply_after_first_frame(&mut self, reply: HeldReply) {
        let mut shown = self.shown.clone();
        let until = Instant::now() + FIRST_FRAME_WAIT;
        self.reply = Some(tokio::spawn(async move {
            let after = match timeout_at(until, async { shown.wait_for(|shown| *shown).await.is_ok() }).await {
                Ok(true) => "first_frame",
                Ok(false) => "view_ended",
                Err(_) => "timeout",
            };
            reply.send(after).await;
        }));
    }
}

/// Before the call starts: with a camera view, a realtime text start's reply
/// request waits for its first frame, and each hand-off carries its newest.
pub(crate) fn prepare<R, W, P>(own: Option<&OwnCamera>, call: &mut MediaCall<'_, R, W, P>)
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
    P: echo_media::MediaPeer,
{
    let viewed = own.is_some_and(|own| own.vision().is_some());
    call.hold_text_reply(viewed);
    call.handoff_image(latest::path().filter(|_| viewed).as_deref());
}

/// Start the call's camera view when the camera may stream into it. A text
/// start's held reply request goes after the view's first frame, or at once
/// without a view.
pub(crate) async fn start<R, W, P>(
    own: Option<&OwnCamera>,
    call: &mut MediaCall<'_, R, W, P>,
    trace: Option<Trace>,
) -> Option<Vision>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
    P: echo_media::MediaPeer,
{
    let reply = call.held_reply();
    let mut vision = camera_view(own, call.events(), trace);
    match (reply, &mut vision) {
        (Some(reply), Some(vision)) => vision.reply_after_first_frame(reply),
        (Some(reply), None) => reply.send("no_view").await,
        (None, _) => {}
    }
    vision
}

fn camera_view(own: Option<&OwnCamera>, events: Option<Arc<dyn EventChannel>>, trace: Option<Trace>) -> Option<Vision> {
    let (source, config) = own?.vision()?;
    // Outside a call's scope there are no runs: the view streams at once.
    let look = LOOK
        .try_with(watch::Sender::subscribe)
        .unwrap_or_else(|_| watch::channel(Look::Listening).1);
    Some(spawn_saving(source, config, (events?, look), trace, latest::path()))
}

#[cfg(test)]
pub(crate) fn spawn(
    source: Arc<dyn FrameSource>,
    config: VisionConfig,
    channels: (Arc<dyn EventChannel>, watch::Receiver<Look>),
    trace: Option<Trace>,
) -> Vision {
    spawn_saving(source, config, channels, trace, None)
}

/// Run a view that also keeps its newest frame at `latest`.
fn spawn_saving(
    source: Arc<dyn FrameSource>,
    config: VisionConfig,
    (events, look): (Arc<dyn EventChannel>, watch::Receiver<Look>),
    trace: Option<Trace>,
    latest: Option<PathBuf>,
) -> Vision {
    let (stop, stopped) = oneshot::channel();
    let (shown, seen) = watch::channel(false);
    let view = View {
        config,
        events,
        look,
        trace,
        shown,
        sends: Sends::default(),
        latest: Latest::new(latest),
    };
    Vision {
        stop: Some(stop),
        task: Some(tokio::spawn(view.run(source, stopped))),
        shown: seen,
        reply: None,
    }
}

struct View {
    config: VisionConfig,
    events: Arc<dyn EventChannel>,
    look: watch::Receiver<Look>,
    trace: Option<Trace>,
    shown: watch::Sender<bool>,
    sends: Sends,
    /// The newest frame sent, on disk; removed when the stream stops.
    latest: Latest,
}

/// One stream's `oai-events` sends: how long each took to queue, how many
/// found the send buffer full, and the most it held just after one.
#[derive(Default)]
struct Sends {
    count: u32,
    full: u32,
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

impl View {
    async fn run(mut self, source: Arc<dyn FrameSource>, mut stopped: oneshot::Receiver<()>) {
        let max_message = self.events.max_message();
        let max_bytes = policy::budget(self.config.max_frame_bytes, max_message);
        if max_bytes < policy::MIN_FRAME_BYTES {
            return self.note("vision.stream_stopped", json!({"reason": "budget"}));
        }
        let request = FrameRequest {
            interval: self.config.speaking_interval.min(self.config.idle_interval),
            max_bytes,
            max_duration: MAX_STREAM,
        };
        let interval_ms = u64::try_from(request.interval.as_millis()).unwrap_or(u64::MAX);
        let mut policy = Policy::new(self.config.keep_frames, max_message);
        // Each run streams anew; any other end is the call's last.
        while self.opened(&mut stopped).await {
            let feed = match source.start(request) {
                Ok(feed) => feed,
                Err(end) => return self.note("vision.stream_stopped", json!({"reason": end.reason()})),
            };
            self.note(
                "vision.stream_started",
                json!({"interval_ms": interval_ms, "max_bytes": max_bytes, "max_message": max_message}),
            );
            policy.restart();
            self.sends = Sends::default();
            let _ = self.events.buffered_high();
            let reason = self.send(feed, &mut policy, &mut stopped).await;
            self.latest.remove();
            let sends = self.sends.fields(self.events.buffered_high());
            self.note("vision.stream_stopped", json!({ "reason": reason, "sends": sends }));
            if reason != "run_ended" {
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

    /// Send the newest frame at the speech-dependent rate until the stream,
    /// the channel, the run or the call ends; then the feed drops and the app
    /// stops.
    async fn send(
        &mut self,
        mut feed: FrameFeed,
        policy: &mut Policy,
        stopped: &mut oneshot::Receiver<()>,
    ) -> &'static str {
        let mut next = Instant::now();
        let mut look = *self.look.borrow();
        let mut look_open = true;
        loop {
            if let Some(end) = *feed.ended.borrow_and_update() {
                return end.reason();
            }
            tokio::select! {
                biased;
                _ = &mut *stopped => return "call_ended",
                changed = feed.ended.changed() => {
                    if changed.is_err() && feed.ended.borrow().is_none() {
                        return "camera_unavailable";
                    }
                }
                // The first frame goes out as soon as the app sends it.
                changed = feed.frames.changed(), if !policy.started() => {
                    if changed.is_err() {
                        return "camera_unavailable";
                    }
                    if look != Look::Answering {
                        next = Instant::now();
                    }
                }
                changed = self.look.changed(), if look_open => {
                    look_open = changed.is_ok();
                    let was = std::mem::replace(&mut look, *self.look.borrow());
                    let Some(due) = self.due(was, look, next) else { return "run_ended" };
                    next = due;
                }
                () = sleep_until(next) => {
                    next = Instant::now() + self.interval();
                    let frame = feed.frames.borrow().clone();
                    if let Err(reason) = self.tick(policy, frame).await {
                        return reason;
                    }
                }
            }
        }
    }

    /// When the next frame is due after the look changed; none once the run ended.
    fn due(&self, was: Look, look: Look, next: Instant) -> Option<Instant> {
        let now = Instant::now();
        Some(match look {
            Look::Idle => return None,
            Look::Answering => next.max(now + ANSWER_WAIT),
            // The reply is done, or the user speaks again: a fresh view at once.
            _ if was == Look::Answering => now,
            // A faster rate takes effect at once, a slower one after the next send.
            _ => next.min(now + self.interval()),
        })
    }

    fn interval(&self) -> Duration {
        if *self.look.borrow() == Look::Speaking {
            self.config.speaking_interval
        } else {
            self.config.idle_interval
        }
    }

    /// Delete what fell out of the window, then send the newest frame if new.
    async fn tick(&mut self, policy: &mut Policy, frame: Option<Arc<Frame>>) -> Result<(), &'static str> {
        self.prune(policy).await?;
        let Some(frame) = frame else { return Ok(()) };
        let Ok(item) = policy.item(&frame) else { return Ok(()) };
        if self.deliver(item).await? {
            let fields =
                json!({"seq": frame.seq, "bytes": frame.jpeg.len(), "width": frame.width, "height": frame.height});
            self.note("vision.frame_sent", fields);
            self.shown.send_replace(true);
            self.latest.write(&frame.jpeg);
            policy.sent(frame);
            // Prune at once so the conversation never bills more than `keep`.
            self.prune(policy).await?;
        }
        Ok(())
    }

    async fn prune(&mut self, policy: &mut Policy) -> Result<(), &'static str> {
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
    async fn deliver(&mut self, event: String) -> Result<bool, &'static str> {
        let started = Instant::now();
        let sent = self.events.send_event(event).await;
        self.sends.took(started.elapsed(), !matches!(sent, Ok(false)));
        match sent {
            Ok(queued) => Ok(queued),
            Err(MediaError::NotConnected) => Ok(false),
            Err(_) => Err("send_failed"),
        }
    }

    fn note(&self, event: &'static str, fields: serde_json::Value) {
        if let Some(trace) = &self.trace {
            let _ = trace.clone().record(event, None, fields);
        }
    }
}

#[cfg(test)]
mod latest_tests;
#[cfg(test)]
mod vision_tests;
