//! Captions for streams that ask for them with `captions=1`. Sending never
//! takes a slot a screen frame may need and never waits for a stream. Unlike
//! lip sync, it waits for the server's lock: the caption task sends, not the
//! voice path, and a clear must not be lost to a frame published that instant.
//! A newer copy of a line that is still queued for a stream replaces the
//! queued copy, so a slow page skips straight to the latest text.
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

/// What one caption send did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CaptionSent {
    /// Streams that took the event, a replaced queued copy included.
    pub taken: usize,
    /// Some open stream asked for captions when the event was offered.
    pub listening: bool,
}

impl CaptionSender {
    pub(crate) fn new(core: Arc<Mutex<Core>>) -> Self {
        Self { core }
    }

    /// Offer the event to every stream that asked for captions, once the
    /// server's lock is free. Nothing takes it when nobody listens, when every
    /// listener is behind or when a line is over the contract's caps; a
    /// listener that is behind is the only way a listening screen misses it.
    pub async fn send(&self, event: &CaptionEvent) -> CaptionSent {
        let mut core = self.core.lock().await;
        let listening = listening(&core);
        let mut sent = CaptionSent { taken: 0, listening };
        if !listening || !event.body.fits() {
            return sent;
        }
        let Ok(json) = serde_json::to_string(event) else {
            return sent;
        };
        let line = match event.body {
            CaptionBody::Line { line, .. } => Some(line),
            CaptionBody::Clear => None,
        };
        for client in &mut core.clients {
            if let Some(queue) = client.captions.as_mut()
                && !client.frames.is_closed()
                && offer(&client.frames, queue, line, &json)
            {
                sent.taken += 1;
            }
        }
        sent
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
