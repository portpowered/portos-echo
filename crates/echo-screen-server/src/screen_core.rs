use crate::caption::CaptionQueue;
use crate::screen_mouth::Samples;
pub(crate) use crate::screen_stream::Publication;
use echo_contracts::secret::Secret;
use echo_screen_contract::mouth::MouthSample;
use echo_screen_contract::{ScreenFrame, SelfView, UiState};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio::sync::{Mutex, mpsc, watch};

pub(crate) struct Client {
    pub frames: mpsc::Receiver<Publication>,
    pub cancelled: watch::Receiver<bool>,
}

pub(crate) struct Writer {
    pub(crate) frames: mpsc::Sender<Publication>,
    pub(crate) cancel: watch::Sender<bool>,
    /// The client asked for lip-sync batches on this stream.
    mouth: bool,
    /// The client asked for captions on this stream: what it has queued.
    pub(crate) captions: Option<CaptionQueue>,
    /// The client asked for A2UI messages on this stream.
    pub(crate) a2ui: bool,
}

/// Queue slots a lip-sync batch never takes: screen frames keep them.
pub(crate) const MOUTH_RESERVE: usize = 24;

#[derive(PartialEq, Eq)]
pub(crate) enum PackObservation {
    Unobserved,
    Current(Option<(String, [u8; 32])>),
}

pub(crate) struct Core {
    digest: Secret<[u8; 32]>,
    revoked: watch::Sender<bool>,
    draining: bool,
    seq: u64,
    pub pack_revision: u64,
    pub pack_publication: Option<([u8; 32], Option<String>)>,
    pub pack_identity: PackObservation,
    /// The emotes of the active pack, observed with its identity; watchers
    /// hear each change.
    pub pack_emotes: watch::Sender<crate::emotes::PackEmotes>,
    current: Option<String>,
    /// The state `current` shows, so a clock change can show it again.
    state: Option<UiState>,
    /// Settings turned the clock and date off; every frame says so.
    hide_clock: bool,
    /// Where the page shows the camera preview; every frame says so.
    self_view: Option<SelfView>,
    /// The A2UI messages that rebuild the open surface on a new stream.
    pub(crate) a2ui_replay: Vec<Arc<str>>,
    /// The Google Maps key the page loads the Maps JavaScript API with, when
    /// the bridge offers `Map`. Only `/a2ui/settings` hands it out.
    pub(crate) maps_key: Option<Secret<String>>,
    pub(crate) clients: Vec<Writer>,
}

impl Core {
    pub fn new(token: &Secret<String>) -> Self {
        Self {
            digest: Secret::new(Sha256::digest(token.expose().as_bytes()).into()),
            revoked: watch::channel(false).0,
            draining: false,
            seq: 0,
            pack_revision: 0,
            pack_identity: PackObservation::Unobserved,
            pack_emotes: watch::channel(crate::emotes::PackEmotes::default()).0,
            pack_publication: None,
            current: None,
            state: None,
            hide_clock: false,
            self_view: None,
            a2ui_replay: Vec::new(),
            maps_key: None,
            clients: Vec::new(),
        }
    }

    /// The active pack as a page now loads it: who it is and what it draws.
    pub(crate) fn observe_pack(&mut self, catalog: &crate::PackCatalog) {
        self.pack_identity = PackObservation::Current(catalog.identity());
        let emotes = catalog.emotes();
        self.pack_emotes.send_if_modified(|held| {
            let changed = *held != emotes;
            *held = emotes;
            changed
        });
    }

    pub fn authorized(&self, token: &str) -> bool {
        let digest = Sha256::digest(token.as_bytes());
        let difference = digest
            .iter()
            .zip(self.digest.expose())
            .fold(0, |sum, (a, b)| sum | (a ^ b));
        !*self.revoked.borrow() && !token.is_empty() && difference == 0
    }

    pub fn revoke(&mut self) {
        self.revoked.send_replace(true);
        self.close_clients();
    }

    pub fn revocation(&self) -> watch::Receiver<bool> {
        self.revoked.subscribe()
    }

    pub(crate) fn camera_key(&self) -> Option<&[u8; 32]> {
        self.accepting().then_some(self.digest.expose())
    }

    pub fn drain(&mut self) {
        self.draining = true;
    }

    pub fn accepting(&self) -> bool {
        !self.draining && !*self.revoked.borrow()
    }

    fn close_clients(&mut self) {
        for client in self.clients.drain(..) {
            client.cancel.send_replace(true);
        }
    }

    #[cfg(test)]
    pub fn attach(&mut self, cancel: watch::Sender<bool>) -> Option<Client> {
        self.attach_with(cancel, false, false)
    }

    #[cfg(test)]
    pub fn attach_with(&mut self, cancel: watch::Sender<bool>, mouth: bool, captions: bool) -> Option<Client> {
        self.attach_streams(cancel, mouth, captions, false)
    }

    pub fn attach_streams(
        &mut self,
        cancel: watch::Sender<bool>,
        mouth: bool,
        captions: bool,
        a2ui: bool,
    ) -> Option<Client> {
        if self.draining {
            return None;
        }
        self.clients.retain(|client| !client.frames.is_closed());
        if self.clients.len() == 32 {
            return None;
        }
        let (tx, frames) = mpsc::channel(32);
        let cancelled = cancel.subscribe();
        if let Some(current) = &self.current {
            let _ = tx.try_send(Publication::Frame(current.clone()));
        }
        for message in self.a2ui_replay.iter().filter(|_| a2ui) {
            let _ = tx.try_send(Publication::A2ui(message.clone()));
        }
        self.clients.push(Writer {
            frames: tx,
            cancel,
            mouth,
            captions: captions.then(CaptionQueue::default),
            a2ui,
        });
        Some(Client { frames, cancelled })
    }

    pub fn publish(&mut self, state: UiState) -> bool {
        let Some(seq) = self.seq.checked_add(1) else {
            return false;
        };
        self.seq = seq;
        let frame = ScreenFrame {
            seq,
            state,
            hide_clock: self.hide_clock,
            self_view: self.self_view,
        };
        let Ok(wire) = serde_json::to_string(&frame) else {
            return false;
        };
        self.state = Some(frame.state);
        self.current = Some(wire.clone());
        if self.draining {
            return true;
        }
        self.broadcast(&Publication::Frame(wire));
        true
    }

    /// Show or hide the clock and date from now on. A change shows the
    /// current state again under the next sequence number, so every open page
    /// applies it at once; the same value publishes nothing.
    pub fn set_clock(&mut self, shown: bool) -> bool {
        if self.hide_clock != shown {
            return true;
        }
        self.hide_clock = !shown;
        match self.state.clone() {
            Some(state) => self.publish(state),
            None => true,
        }
    }

    /// Show the camera preview here, or none. Like the clock, a change shows
    /// the current state again under the next sequence number.
    pub fn set_self_view(&mut self, view: Option<SelfView>) -> bool {
        if self.self_view == view {
            return true;
        }
        self.self_view = view;
        match self.state.clone() {
            Some(state) => self.publish(state),
            None => true,
        }
    }

    pub fn pack_reload(&mut self, active: Option<&str>) -> bool {
        if !self.accepting() || self.pack_revision == 9_007_199_254_740_991 {
            return false;
        }
        self.pack_revision += 1;
        self.broadcast(&Publication::PackReload(
            serde_json::json!({"version":1,"revision":self.pack_revision,"active":active}).to_string(),
        ));
        true
    }

    /// Some open stream asked for lip sync.
    pub fn mouth_wanted(&self) -> bool {
        self.accepting()
            && self
                .clients
                .iter()
                .any(|client| client.mouth && !client.frames.is_closed())
    }

    /// Offer one lip-sync batch to the streams that asked for it. It is worth
    /// nothing late: a stream with a backlog misses the batch and stays open,
    /// and the batch never takes a slot a screen frame may need. Returns the
    /// streams that took it. The frame sequence and snapshot are untouched.
    pub fn offer_mouth_samples(&self, sent_ms: u64, samples: &[MouthSample]) -> usize {
        let publication = Publication::Mouth(Samples::new(sent_ms, samples));
        self.clients
            .iter()
            .filter(|client| client.mouth && client.frames.capacity() > MOUTH_RESERVE)
            .filter(|client| client.frames.try_send(publication.clone()).is_ok())
            .count()
    }

    fn broadcast(&mut self, publication: &Publication) {
        self.clients.retain(|client| {
            if client.frames.try_send(publication.clone()).is_ok() {
                true
            } else {
                client.cancel.send_replace(true);
                false
            }
        });
    }
}

pub(crate) async fn pump(
    core: Arc<Mutex<Core>>,
    mut states: mpsc::Receiver<UiState>,
    mut requests: mpsc::Receiver<tokio::sync::oneshot::Sender<()>>,
    stop: watch::Sender<bool>,
) {
    let stop_rx = stop.subscribe();
    let mut requests_open = true;
    loop {
        tokio::select! {
            biased;
            () = crate::cancelled(stop_rx.clone()) => break,
            request = requests.recv(), if requests_open => {
                let Some(ack) = request else { requests_open = false; continue; };
                // Snapshot a finite FIFO prefix: concurrent producers cannot prolong this barrier.
                let prefix = states.len();
                let mut current = core.lock().await;
                if *stop.borrow() { break; }
                let mut committed = true;
                for _ in 0..prefix {
                    if !states.try_recv().is_ok_and(|state| current.publish(state)) {
                        committed = false;
                        break;
                    }
                }
                if !committed || *stop.borrow() { break; }
                let _ = ack.send(());
            }
            state = states.recv() => {
                let Some(state) = state else { break; };
                let mut current = core.lock().await;
                if *stop.borrow() || !current.publish(state) { break; }
            }
        }
    }
    core.lock().await.revoke();
    stop.send_replace(true);
}

#[cfg(test)]
mod tests;
