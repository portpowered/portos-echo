//! The realtime call's camera view: sampled JPEG frames sent as user image
//! items over the call's `oai-events` channel, with older frames deleted.
//!
//! The model bills every image still in the conversation on each reply, so
//! only the newest few stay. The camera streams only while a run of the call
//! is open: a call kept between wakes keeps no camera on and sends nothing.
//! A frame never reaches a trace: only its sequence, size and dimensions do.
//!
//! The view sends the newest frame once a second whatever the user's speech
//! (owner, 2026-12-08). The only wait is from the end of the user's speech
//! until the reply to it starts, a fraction of a second, so the newest item
//! that reply reads is the user's question, never a picture (`pace`).
//!
//! A camera end during a run does not end the view: it starts the stream
//! again after a bounded backoff (`view`), and every run streams anew.
//!
//! A text start's reply request waits for the view's first frame, so the
//! model sees the camera before it answers; at most `FIRST_FRAME_WAIT`.
//!
//! Each frame sent is also the newest frame on disk (`latest`), which every
//! hand-off to the runner carries, until the view stops.
mod latest;
mod pace;
mod policy;
mod view;

use crate::{
    bridge_codex::{HeldReply, MediaCall},
    bridge_endpoint::{OwnCamera, camera_stream::FrameSource},
    bridge_trace::Trace,
};
use echo_config::VisionConfig;
use echo_media::EventChannel;
use latest::Latest;
use std::{future::Future, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    sync::{oneshot, watch},
    task::JoinHandle,
    time::{Instant, timeout_at},
};
use view::{Sends, View};

/// The app stops a stream by itself after this long; calls end well before.
const MAX_STREAM: Duration = Duration::from_secs(3_600);
/// The longest a text start's reply waits for the view's first frame. The
/// Echo's camera sent its first ~1.2 s after the reply was requested; a
/// camera that never sends one delays the reply by this much, no more.
const FIRST_FRAME_WAIT: Duration = Duration::from_secs(2);

/// What a call's camera view follows: no run open, or the user's turn in the
/// open run, waiting or not for the reply to their speech to start.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Look {
    /// Between runs: no stream, so no camera.
    #[default]
    Idle,
    Listening,
    /// The user's speech ended and its reply has not started: no frame may follow it.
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
    let look = if speaking { Look::Listening } else { Look::Answering };
    set(|now| if now == Look::Idle { now } else { look });
}

/// The reply to the user's speech started: its input is fixed, so the view
/// sends frames again.
pub(crate) fn reply_started() {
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

#[cfg(test)]
mod latest_tests;
#[cfg(test)]
mod resume_tests;
#[cfg(test)]
mod vision_tests;

#[cfg(test)]
mod bus_tests {
    use super::*;
    use crate::bridge_endpoint::{
        camera_stream::FrameRequest,
        own_tests::{JPEG, own_camera},
    };

    #[tokio::test(start_paused = true)]
    async fn vision_uses_bus() {
        let (own, camera) = own_camera(None);
        let own = own.with_vision(&vision_tests::config(), true);
        let events = vision_tests::Channel::new(65_536);
        let view = camera_view(Some(&own), Some(events.clone()), None).unwrap();
        tokio::time::sleep(Duration::from_millis(1)).await;
        camera.frame(7, &JPEG);
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert_eq!(vision_tests::ids(&events.sent()), ["vis_7"]);
        let _second_reader = own.vision().unwrap().0.start(FrameRequest {
            interval: Duration::from_secs(1),
            max_bytes: 48_912,
            max_duration: MAX_STREAM,
        }).unwrap();
        assert_eq!(camera.requests.lock().unwrap().len(), 1, "one upstream stream for both readers");
        view.finish().await;
    }
}
