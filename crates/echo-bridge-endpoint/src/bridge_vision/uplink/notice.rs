//! What the voice is told about its camera: one quiet `session.thinking.append`
//! on the call's data channel each time the camera goes off or comes back, so it
//! never describes a frozen picture. The voice starts out believing the camera
//! is on, as its prompt says.
use super::CallMedia;
use crate::bridge_endpoint::camera_stream::StreamEnd;
use serde_json::json;
use tokio::sync::watch;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Camera {
    On,
    /// The run ended: the camera is off until the next one.
    Resting,
    Covered,
    Muted,
    Away,
    /// This call never gets video; no later change matters.
    NoVideo,
}

impl From<StreamEnd> for Camera {
    fn from(end: StreamEnd) -> Self {
        match end {
            StreamEnd::Shuttered => Self::Covered,
            StreamEnd::Muted => Self::Muted,
            _ => Self::Away,
        }
    }
}

impl Camera {
    pub(super) const fn text(self) -> &'static str {
        match self {
            Self::On => "The camera is on again, and its live video arrives now.",
            Self::Resting => {
                "The camera is off until the user next speaks with you. Treat every earlier picture as history."
            }
            Self::Covered => {
                "The camera is off: its shutter is closed. No new picture arrives; treat every earlier one as \
                 history. If the user asks you to look, say that the camera is covered."
            }
            Self::Muted => {
                "The camera is off: the Echo is muted. No new picture arrives; treat every earlier one as history. \
                 If the user asks you to look, say to unmute the Echo to use the camera."
            }
            Self::Away => {
                "The camera is off: it is not available right now. No new picture arrives; treat every earlier one \
                 as history. If the user asks you to look, say that you can't see right now."
            }
            Self::NoVideo => {
                "This call has no live video from the camera, so you see no picture yourself. When the user asks you \
                 to look, hand the request off: the background agent gets the camera's newest picture."
            }
        }
    }
}

pub(super) struct Notice {
    media: watch::Receiver<CallMedia>,
    now: Camera,
    /// The voice has not been told of `now` yet.
    owed: bool,
    sent: u32,
}

impl Notice {
    pub(super) fn new(media: watch::Receiver<CallMedia>) -> Self {
        Self {
            media,
            now: Camera::On,
            owed: false,
            sent: 0,
        }
    }

    pub(super) fn now(&self) -> Camera {
        self.now
    }

    /// Tell the voice of a change, once. A channel that is full or not open yet
    /// is tried again later, with what holds then.
    pub(super) async fn tell(&mut self, camera: Camera) {
        if self.now != camera && self.now != Camera::NoVideo {
            self.now = camera;
            self.owed = true;
        }
        self.retry().await;
    }

    /// Send what the voice has not been told yet.
    pub(super) async fn retry(&mut self) {
        if !self.owed {
            return;
        }
        let events = self.media.borrow().events.clone();
        let Some(events) = events else { return };
        let event = json!({"type": "session.thinking.append", "event_id": format!("camera_{}", self.sent),
            "delegation_id": null, "content": self.now.text()});
        if matches!(events.send_event(event.to_string()).await, Ok(true)) {
            self.owed = false;
            self.sent += 1;
        }
    }
}
