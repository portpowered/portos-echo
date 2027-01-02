//! What one screen stream carries: the unnamed frame event and the named
//! events a stream receives, some only when it asked for them.
pub(crate) mod a2ui;
use crate::caption::Slot;
use crate::screen_mouth::Samples;
use std::sync::Arc;

#[derive(Clone)]
pub(crate) enum Publication {
    Frame(String),
    PackReload(String),
    Mouth(Samples),
    Caption(Slot),
    /// One A2UI server message, for streams that asked with `a2ui=1`.
    A2ui(Arc<str>),
    /// A command for the single paired audio player. Never replayed.
    Playback(Arc<str>),
}

impl Publication {
    pub fn event(self) -> axum::response::sse::Event {
        let event = axum::response::sse::Event::default();
        match self {
            Self::Frame(data) => event.data(data),
            Self::PackReload(data) => event.event("screen-pack-reload").data(data),
            Self::Mouth(samples) => event.event("mouth").data(samples.json()),
            Self::Caption(slot) => slot.event(event),
            Self::A2ui(data) => event.event(echo_screen_contract::a2ui::EVENT).data(&*data),
            Self::Playback(data) => event.event("playback").data(&*data),
        }
    }

    #[cfg(test)]
    pub fn name(&self) -> Option<&'static str> {
        match self {
            Self::Frame(_) => None,
            Self::PackReload(_) => Some("screen-pack-reload"),
            Self::Mouth(_) => Some("mouth"),
            Self::Caption(_) => Some("caption"),
            Self::A2ui(_) => Some(echo_screen_contract::a2ui::EVENT),
            Self::Playback(_) => Some("playback"),
        }
    }

    #[cfg(test)]
    pub fn data(&self) -> String {
        match self {
            Self::Frame(data) | Self::PackReload(data) => data.clone(),
            Self::Mouth(samples) => samples.json(),
            Self::Caption(slot) => slot.data(),
            Self::A2ui(data) | Self::Playback(data) => data.to_string(),
        }
    }
}
