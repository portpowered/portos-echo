//! A remote camera's live view on the screen (`CameraStream`), held by the
//! bridge: per camera endpoint one upstream WebRTC session (signalled through
//! Port OS's `rtc-session`), opened at the first page that asks, renewed
//! before the camera ends it, and fanned out on the Echo to every page that
//! shows it ([`live::Live`]). A page's open answers it with a local peer of
//! that fan-out, so the config it gets has no ICE servers. An upstream that
//! dies is reopened once; dying again soon, it ends its pages. The upstream
//! closes 10 s after its last page leaves, also when a surface replaces its
//! own (the next may show the camera again), at once when the surface closes,
//! and with the bridge. The frames the pages post are kept per camera on the
//! Echo ([`frames::Frames`]); `screen_camera_frame` is one reader. Trace rows
//! carry outcomes, reasons and times; never SDP, ids, labels or images.
mod frames;
mod live;
mod portos;
mod screen;
mod source;

pub(crate) use portos::{Portos, PortosClient};
pub(crate) use screen::Shown;
pub(super) use screen::{runner_note, shown, voice_note};

use super::{A2ui, Inner, store::Store};
use echo_screen_server::{Bytes, CameraStreams, StreamAnswer, StreamConfig, StreamError, StreamFuture};
use live::Live;
use serde_json::{Value, json};
use source::{Held, Source};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock, PoisonError, Weak},
};
use tokio::{
    task::JoinHandle,
    time::{Duration, Instant},
};

/// The open's own bound: inside the route's 40 s.
const OPEN_TIMEOUT: Duration = Duration::from_secs(38);
/// The upstream stays this long after its last page leaves.
const LINGER: Duration = Duration::from_secs(10);
const FRAME_MAX: usize = 512 * 1024;

/// A task that ends with its handle, unless detached.
struct Abort(Option<JoinHandle<()>>);

impl Abort {
    fn new(task: JoinHandle<()>) -> Self {
        Self(Some(task))
    }

    fn detach(mut self) {
        self.0 = None;
    }
}

impl Drop for Abort {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
        }
    }
}

/// One camera endpoint's live view and who uses it: its pages and the opens
/// under way.
struct Endpoint {
    live: Arc<Live>,
    users: usize,
    linger: Option<Abort>,
}

/// A page's subscriber.
struct Sub {
    shown: Shown,
    _held: Held,
}

#[derive(Default)]
struct State {
    endpoints: HashMap<String, Endpoint>,
    /// Per page session.
    subscribers: HashMap<String, Sub>,
}

/// The screen server's [`CameraStreams`]: made before the screen, then bound
/// to the A2UI surface and given a Port OS client once one is configured.
pub(crate) struct Streams {
    me: Weak<Streams>,
    a2ui: OnceLock<Weak<Inner>>,
    source: Mutex<Option<Arc<dyn Source>>>,
    state: Mutex<State>,
}

/// An open under way holds its endpoint's live view; dropped unkept (failed,
/// or the route dropped the open) it lets go.
struct Ticket {
    streams: Weak<Streams>,
    endpoint: Option<String>,
}

impl Ticket {
    fn keep(mut self) {
        self.endpoint = None;
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if let (Some(streams), Some(endpoint)) = (self.streams.upgrade(), self.endpoint.take()) {
            streams.leave(&endpoint, true);
        }
    }
}

impl Streams {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            me: me.clone(),
            a2ui: OnceLock::new(),
            source: Mutex::default(),
            state: Mutex::default(),
        })
    }

    pub(super) fn bind(&self, inner: &Arc<Inner>) {
        let _ = self.a2ui.set(Arc::downgrade(inner));
    }

    pub(crate) fn attach_portos(&self, portos: Arc<dyn Portos>) {
        self.attach_source(Arc::new(source::PortosSource::new(portos)));
    }

    fn attach_source(&self, source: Arc<dyn Source>) {
        *self.source.lock().unwrap_or_else(PoisonError::into_inner) = Some(source);
    }

    fn a2ui(&self) -> Option<A2ui> {
        let inner = self.a2ui.get()?.upgrade()?;
        Some(A2ui { inner })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn trace(&self, event: &str, fields: Value) {
        if let Some(a2ui) = self.a2ui() {
            a2ui.trace(event, fields);
        }
    }

    fn source(&self) -> Result<Arc<dyn Source>, StreamError> {
        self.source
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| StreamError::Refused("Port OS is not linked.".into()))
    }

    async fn resolve(&self, surface: &str, component: &str) -> Result<Shown, StreamError> {
        let a2ui = self.a2ui().ok_or(StreamError::NotShown)?;
        let store = a2ui.inner.store.lock().await;
        shown(&store)
            .into_iter()
            .find(|shown| shown.surface == surface && shown.component == component)
            .ok_or(StreamError::NotShown)
    }

    /// Use `endpoint`'s live view, made if needed; it stays while the ticket does.
    fn join(&self, endpoint: &str) -> (Arc<Live>, Ticket) {
        let mut state = self.state();
        let entry = state.endpoints.entry(endpoint.to_owned()).or_insert_with(|| Endpoint {
            live: Live::new(endpoint),
            users: 0,
            linger: None,
        });
        entry.users += 1;
        entry.linger = None;
        let ticket = Ticket {
            streams: self.me.clone(),
            endpoint: Some(endpoint.to_owned()),
        };
        (entry.live.clone(), ticket)
    }

    /// One user of `endpoint` left; the last one closes its upstream, after
    /// [`LINGER`] when `linger`, else now.
    fn leave(&self, endpoint: &str, linger: bool) {
        let mut state = self.state();
        let Some(entry) = state.endpoints.get_mut(endpoint) else {
            return;
        };
        entry.users = entry.users.saturating_sub(1);
        if entry.users > 0 {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let me = self.me.clone();
        if linger {
            let live = Arc::downgrade(&entry.live);
            entry.linger = Some(Abort::new(runtime.spawn(lingered(me, live))));
        } else if let Some(gone) = state.endpoints.remove(endpoint) {
            runtime.spawn(async move {
                if let Some(streams) = me.upgrade() {
                    streams.close(&gone.live, "closed", false).await;
                }
            });
        }
    }

    /// The surface changed: end the pages whose component it no longer shows.
    /// A replaced surface's cameras linger (the next may show them once its
    /// components arrive); a closed one's close now. `replaced` is a delete's
    /// reason; otherwise the open surface tells.
    pub(super) fn follow(&self, store: &Store, replaced: Option<bool>) {
        let now = shown(store);
        let open = store.open().map(|open| open.id().to_owned());
        let gone: Vec<Sub> = {
            let mut state = self.state();
            let ended: Vec<String> = (state.subscribers.iter())
                .filter(|(_, sub)| !now.iter().any(|shown| shown.same(&sub.shown)))
                .map(|(session, _)| session.clone())
                .collect();
            ended
                .iter()
                .filter_map(|session| state.subscribers.remove(session))
                .collect()
        };
        for sub in gone {
            let replaced = replaced.unwrap_or_else(|| open.as_ref().is_some_and(|open| *open != sub.shown.surface));
            let reason = if replaced { "replaced" } else { "closed" };
            self.trace("camera_stream.end", json!({ "reason": reason }));
            self.leave(&sub.shown.endpoint, replaced || open.is_some());
        }
    }

    /// The bridge stops: end every page and close every upstream, briefly.
    pub(super) async fn shutdown(&self) {
        let (endpoints, subscribers) = {
            let mut state = self.state();
            (
                std::mem::take(&mut state.endpoints),
                std::mem::take(&mut state.subscribers),
            )
        };
        for _ in subscribers.values() {
            self.trace("camera_stream.end", json!({ "reason": "closed" }));
        }
        drop(subscribers);
        for endpoint in endpoints.into_values() {
            self.close(&endpoint.live, "closed", false).await;
        }
    }

    /// `live`'s upstream ended for good: its pages end with `reason`, their
    /// sessions with them, and the live view closes.
    async fn end_live(&self, live: &Arc<Live>, reason: &'static str) {
        let pages: Vec<Sub> = {
            let mut state = self.state();
            if (state.endpoints.get(&live.endpoint)).is_some_and(|entry| Arc::ptr_eq(&entry.live, live)) {
                state.endpoints.remove(&live.endpoint);
            }
            let ended: Vec<String> = (state.subscribers.iter())
                .filter(|(_, sub)| sub.shown.endpoint == live.endpoint)
                .map(|(session, _)| session.clone())
                .collect();
            ended
                .iter()
                .filter_map(|session| state.subscribers.remove(session))
                .collect()
        };
        for _ in &pages {
            self.trace("camera_stream.end", json!({ "reason": reason }));
        }
        drop(pages);
        self.close(live, reason, true).await;
    }

    async fn opened(&self, surface: &str, component: &str, offer: String) -> Result<StreamAnswer, StreamError> {
        let shown = self.resolve(surface, component).await?;
        let source = self.source()?;
        let (live, ticket) = self.join(&shown.endpoint);
        self.upstream(&live, &source).await?;
        let (held, sdp) = source.subscribe(&live.fanout, &offer).await?;
        // The surface may have closed while the camera answered.
        if !self.resolve(surface, component).await.is_ok_and(|now| now.same(&shown)) {
            return Err(StreamError::NotShown);
        }
        let session = portos::uuid().ok_or_else(|| StreamError::Refused("No session id is available.".into()))?;
        ticket.keep();
        let sub = Sub { shown, _held: held };
        self.state().subscribers.insert(session.clone(), sub);
        Ok(StreamAnswer { session, sdp })
    }
}

/// Close the upstream of a live view no page came back to.
async fn lingered(streams: Weak<Streams>, live: Weak<Live>) {
    tokio::time::sleep(LINGER).await;
    let (Some(streams), Some(live)) = (streams.upgrade(), live.upgrade()) else {
        return;
    };
    let idle = {
        let mut state = streams.state();
        let ours = state
            .endpoints
            .get(&live.endpoint)
            .is_some_and(|entry| entry.users == 0 && Arc::ptr_eq(&entry.live, &live));
        ours.then(|| state.endpoints.remove(&live.endpoint)).flatten()
    };
    if let Some(idle) = idle {
        // The entry held this task's handle: detached, the close runs to its end.
        if let Some(linger) = idle.linger {
            linger.detach();
        }
        streams.close(&idle.live, "idle", false).await;
    }
}

impl CameraStreams for Streams {
    fn config<'a>(
        &'a self,
        surface: &'a str,
        component: &'a str,
    ) -> StreamFuture<'a, Result<StreamConfig, StreamError>> {
        Box::pin(async move {
            // The page's peer is the bridge's, on this device: no ICE servers.
            self.resolve(surface, component).await?;
            Ok(StreamConfig::default())
        })
    }

    fn open<'a>(
        &'a self,
        surface: &'a str,
        component: &'a str,
        sdp: String,
    ) -> StreamFuture<'a, Result<StreamAnswer, StreamError>> {
        Box::pin(async move {
            let started = Instant::now();
            let outcome = match tokio::time::timeout(OPEN_TIMEOUT, self.opened(surface, component, sdp)).await {
                Ok(outcome) => outcome,
                Err(_) => Err(StreamError::Timeout),
            };
            let label = match &outcome {
                Ok(_) => "answered",
                Err(StreamError::NotShown) => "not_shown",
                Err(StreamError::Refused(_)) => "refused",
                Err(StreamError::Timeout) => "timeout",
                Err(StreamError::TooLarge) => "too_large",
            };
            let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            self.trace("camera_stream.open", json!({ "outcome": label, "ms": ms }));
            outcome
        })
    }

    fn end<'a>(&'a self, session: &'a str) -> StreamFuture<'a, ()> {
        Box::pin(async move {
            let sub = self.state().subscribers.remove(session);
            if let Some(sub) = sub {
                self.trace("camera_stream.end", json!({ "reason": "closed" }));
                self.leave(&sub.shown.endpoint, true);
            }
        })
    }

    fn frame(&self, session: &str, jpeg: Bytes) -> Result<(), StreamError> {
        if jpeg.len() > FRAME_MAX {
            return Err(StreamError::TooLarge);
        }
        let state = self.state();
        let endpoint = state.subscribers.get(session).map(|sub| &sub.shown.endpoint);
        let entry = endpoint.and_then(|endpoint| state.endpoints.get(endpoint));
        let entry = entry.ok_or(StreamError::NotShown)?;
        // Published under the state lock, so an ended page posts no late frame.
        entry.live.frames.publish(jpeg);
        Ok(())
    }
}

#[cfg(test)]
mod source_tests;
#[cfg(test)]
mod tests;
