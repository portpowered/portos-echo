//! The realtime call's camera view: sampled JPEG frames sent as user image
//! items over the call's `oai-events` channel, with older frames deleted.
//!
//! The model bills every image still in the conversation on each reply, so
//! only the newest few stay. A frame never reaches a trace: only its sequence,
//! size and dimensions do.
mod policy;

use crate::{
    bridge_endpoint::{
        OwnCamera,
        camera_stream::{Frame, FrameFeed, FrameRequest, FrameSource},
    },
    bridge_trace::Trace,
};
use echo_config::VisionConfig;
use echo_media::{Error as MediaError, EventChannel};
use policy::Policy;
use serde_json::json;
use std::{future::Future, sync::Arc, time::Duration};
use tokio::{
    sync::{oneshot, watch},
    task::JoinHandle,
    time::{Instant, sleep_until},
};

/// The app stops a stream by itself after this long; calls end well before.
const MAX_STREAM: Duration = Duration::from_secs(3_600);

tokio::task_local! {
    static SPEECH: watch::Sender<bool>;
}

/// Run one call with a speech signal its camera view can follow.
pub(crate) async fn speech_scope<F: Future>(call: F) -> F::Output {
    SPEECH.scope(watch::channel(false).0, call).await
}

/// The user started (`true`) or stopped speaking in the current call.
pub(crate) fn speech(speaking: bool) {
    let _ = SPEECH.try_with(|signal| signal.send_if_modified(|now| std::mem::replace(now, speaking) != speaking));
}

/// A running camera view; dropping it ends the stream as `call_ended`.
pub(crate) struct Vision {
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

impl Drop for Vision {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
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

/// Start the call's camera view when the camera may stream into it.
pub(crate) fn start(
    own: Option<&OwnCamera>,
    events: Option<Arc<dyn EventChannel>>,
    trace: Option<Trace>,
) -> Option<Vision> {
    let (source, config) = own?.vision()?;
    let speech = SPEECH
        .try_with(watch::Sender::subscribe)
        .unwrap_or_else(|_| watch::channel(false).1);
    Some(spawn(source, config, (events?, speech), trace))
}

pub(crate) fn spawn(
    source: Arc<dyn FrameSource>,
    config: VisionConfig,
    (events, speech): (Arc<dyn EventChannel>, watch::Receiver<bool>),
    trace: Option<Trace>,
) -> Vision {
    let (stop, stopped) = oneshot::channel();
    let view = View {
        config,
        events,
        speech,
        trace,
    };
    Vision {
        stop: Some(stop),
        task: Some(tokio::spawn(view.run(source, stopped))),
    }
}

struct View {
    config: VisionConfig,
    events: Arc<dyn EventChannel>,
    speech: watch::Receiver<bool>,
    trace: Option<Trace>,
}

impl View {
    async fn run(mut self, source: Arc<dyn FrameSource>, stopped: oneshot::Receiver<()>) {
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
        let feed = match source.start(request) {
            Ok(feed) => feed,
            Err(end) => return self.note("vision.stream_stopped", json!({"reason": end.reason()})),
        };
        let interval_ms = u64::try_from(request.interval.as_millis()).unwrap_or(u64::MAX);
        self.note(
            "vision.stream_started",
            json!({"interval_ms": interval_ms, "max_bytes": max_bytes, "max_message": max_message}),
        );
        let reason = self
            .send(feed, Policy::new(self.config.keep_frames, max_message), stopped)
            .await;
        self.note("vision.stream_stopped", json!({ "reason": reason }));
    }

    /// Send the newest frame at the speech-dependent rate until the stream,
    /// the channel or the call ends; then the feed drops and the app stops.
    async fn send(
        &mut self,
        mut feed: FrameFeed,
        mut policy: Policy,
        mut stopped: oneshot::Receiver<()>,
    ) -> &'static str {
        let mut next = Instant::now();
        let mut speech_open = true;
        loop {
            if let Some(end) = *feed.ended.borrow_and_update() {
                return end.reason();
            }
            tokio::select! {
                biased;
                _ = &mut stopped => return "call_ended",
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
                    next = Instant::now();
                }
                changed = self.speech.changed(), if speech_open => {
                    speech_open = changed.is_ok();
                    // A faster rate takes effect at once, a slower one after the next send.
                    next = next.min(Instant::now() + self.interval());
                }
                () = sleep_until(next) => {
                    next = Instant::now() + self.interval();
                    let frame = feed.frames.borrow().clone();
                    if let Err(reason) = self.tick(&mut policy, frame).await {
                        return reason;
                    }
                }
            }
        }
    }

    fn interval(&self) -> Duration {
        if *self.speech.borrow() {
            self.config.speaking_interval
        } else {
            self.config.idle_interval
        }
    }

    /// Delete what fell out of the window, then send the newest frame if new.
    async fn tick(&self, policy: &mut Policy, frame: Option<Arc<Frame>>) -> Result<(), &'static str> {
        self.prune(policy).await?;
        let Some(frame) = frame else { return Ok(()) };
        let Ok(item) = policy.item(&frame) else { return Ok(()) };
        if self.deliver(item).await? {
            let fields =
                json!({"seq": frame.seq, "bytes": frame.jpeg.len(), "width": frame.width, "height": frame.height});
            self.note("vision.frame_sent", fields);
            policy.sent(frame);
            // Prune at once so the conversation never bills more than `keep`.
            self.prune(policy).await?;
        }
        Ok(())
    }

    async fn prune(&self, policy: &mut Policy) -> Result<(), &'static str> {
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
    async fn deliver(&self, event: String) -> Result<bool, &'static str> {
        match self.events.send_event(event).await {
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
mod vision_tests;
