//! The scripted Live model's side of a call.
use super::*;
use echo_bridge::bridge_codex::{Event, MediaEvent};

const FRAME: Duration = Duration::from_millis(20);

pub(super) struct Script {
    model: mpsc::Sender<MediaEvent>,
    wire: Wire,
}

impl Script {
    pub(super) fn new(model: mpsc::Sender<MediaEvent>, wire: Wire) -> Self {
        Self { model, wire }
    }

    /// A transcript piece: `user` or `assistant`, a delta or a whole utterance.
    pub(super) async fn said(&self, role: &str, text: &str, done: bool) {
        let _ = self.model.send(bridge_barge::said(role, text, done)).await;
    }

    /// The reply's last word: the whole assistant text, once its audio is sent.
    pub(super) async fn done(&self, text: &str) {
        let text = text.into();
        let _ = self.model.send(MediaEvent::control(Event::ReplyDone { text })).await;
    }

    /// Reply audio faster than real time: the bridge queues what the device
    /// is not owed yet.
    pub(super) async fn burst(&self, frames: usize, level: i16) {
        for _ in 0..frames {
            if self.model.send(MediaEvent::audio([level; 320])).await.is_err() {
                return;
            }
        }
    }

    /// Reply audio at the speaker's pace.
    pub(super) async fn paced(&self, frames: usize, level: i16) {
        for _ in 0..frames {
            // A call that ended early fails in the run's result, not here.
            if self.model.send(MediaEvent::audio([level; 320])).await.is_err() {
                return;
            }
            tokio::time::sleep(FRAME).await;
        }
    }

    /// Wait until the device has received an event of `kind`.
    pub(super) async fn until(&self, kind: &str) -> Instant {
        loop {
            if let Some(at) = echo::arrived(&self.wire, kind) {
                return at;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}
