//! Captions for streams that ask for them with `captions=1`. Like lip sync,
//! sending never waits and never takes a slot a screen frame may need. A newer
//! copy of a line that is still queued for a stream replaces the queued copy,
//! so a slow page skips straight to the latest text.
use crate::screen_core::{Core, MOUTH_RESERVE};
use axum::{extract::Query, http::Uri, response::sse::Event};
use echo_screen_contract::caption::{CaptionBody, CaptionEvent};
use std::sync::{Arc, Mutex as SlotLock, PoisonError};
use tokio::sync::Mutex;

/// One queued caption event. The stream takes the text when it writes the
/// event; until then the sender may replace it with a newer copy of the line.
#[derive(Clone)]
pub(crate) struct Slot(Arc<SlotLock<Option<String>>>);

impl Slot {
    fn new(json: String) -> Self {
        Self(Arc::new(SlotLock::new(Some(json))))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Replace the queued text; false once the stream has already written it.
    fn replace(&self, json: &str) -> bool {
        let mut slot = self.lock();
        let queued = slot.is_some();
        if queued {
            *slot = Some(json.to_owned());
        }
        queued
    }

    pub(crate) fn event(&self, event: Event) -> Event {
        match self.lock().take() {
            Some(json) => event.event("caption").data(json),
            None => event.comment("caption"),
        }
    }

    #[cfg(test)]
    pub(crate) fn data(&self) -> String {
        self.lock().clone().unwrap_or_default()
    }
}

/// What one stream has queued for captions: the line it may still replace.
#[derive(Default)]
pub(crate) struct CaptionQueue {
    line: Option<(u64, Slot)>,
}

/// `/events?...&captions=1` opts one stream in. Other streams never receive
/// the named `caption` event.
pub(crate) fn wanted(uri: &Uri) -> bool {
    Query::<Vec<(String, String)>>::try_from_uri(uri)
        .is_ok_and(|Query(pairs)| pairs.iter().any(|(name, value)| name == "captions" && value == "1"))
}

#[derive(Clone)]
pub struct CaptionSender {
    core: Arc<Mutex<Core>>,
}

impl CaptionSender {
    pub(crate) fn new(core: Arc<Mutex<Core>>) -> Self {
        Self { core }
    }

    /// Some open stream asked for captions. None while the server is busy
    /// this instant: the caller keeps what it last knew. Never waits.
    #[must_use]
    pub fn wanted(&self) -> Option<bool> {
        self.core.try_lock().ok().map(|core| listening(&core))
    }

    /// Offer the event to every stream that asked for captions. Returns how
    /// many took it, a replaced queued copy included: 0 when nobody listens,
    /// when every listener is behind, when the server is busy this instant or
    /// when a line is over the contract's caps. Never waits.
    #[must_use]
    pub fn send(&self, event: &CaptionEvent) -> usize {
        let Ok(mut core) = self.core.try_lock() else {
            return 0;
        };
        if !event.body.fits() || !core.accepting() {
            return 0;
        }
        let Ok(json) = serde_json::to_string(event) else {
            return 0;
        };
        let line = match event.body {
            CaptionBody::Line { line, .. } => Some(line),
            CaptionBody::Clear => None,
        };
        let mut taken = 0;
        for client in &mut core.clients {
            if let Some(queue) = client.captions.as_mut()
                && !client.frames.is_closed()
                && offer(&client.frames, queue, line, &json)
            {
                taken += 1;
            }
        }
        taken
    }
}

fn listening(core: &Core) -> bool {
    core.accepting()
        && core
            .clients
            .iter()
            .any(|client| client.captions.is_some() && !client.frames.is_closed())
}

fn offer(
    frames: &tokio::sync::mpsc::Sender<crate::screen_core::Publication>,
    queue: &mut CaptionQueue,
    line: Option<u64>,
    json: &str,
) -> bool {
    if let (Some(line), Some((queued, slot))) = (line, &queue.line)
        && *queued == line
        && slot.replace(json)
    {
        return true;
    }
    if frames.capacity() <= MOUTH_RESERVE {
        return false;
    }
    let slot = Slot::new(json.to_owned());
    if frames
        .try_send(crate::screen_core::Publication::Caption(slot.clone()))
        .is_err()
    {
        return false;
    }
    queue.line = line.map(|line| (line, slot));
    true
}

#[cfg(test)]
#[path = "screen_caption_tests.rs"]
mod tests;
