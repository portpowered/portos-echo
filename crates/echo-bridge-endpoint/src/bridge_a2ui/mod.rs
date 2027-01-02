//! Agent-driven screen content (ADR 0044; design 2026-12-02-a2ui-screen.md,
//! section 4.4). The bridge keeps the one live surface, checks and sends what
//! the runner's screen tools write, answers what the page reports, routes the
//! page's agent actions to a model, and closes an untouched surface. Traces
//! carry ids, component names, counts, catalog ids, action names and error
//! codes; never data model values, URLs, text or coordinates.
mod camera_stream;
mod maps;
mod page;
mod playback;
mod route;
mod skill;
mod store;
mod tools;
mod validate;
mod wakes;

pub use camera_stream::Streams as CameraStreams;
pub use tools::{CLOSE, NAMES, RENDER};
pub use validate::Seen;

use crate::bridge_trace::Trace;
use echo_screen_contract::a2ui::{ClientMessage, DeleteSurface, ServerMessage};
use echo_screen_server::A2uiSender;
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex, OnceLock, PoisonError,
    atomic::{AtomicBool, Ordering},
};
use tokio::{
    sync::{Mutex as AsyncMutex, Notify, mpsc, watch},
    time::{Duration, Instant},
};

/// A clonable handle on the screen's surface. One consumer task reads the
/// page's messages; tools and routes share the store through this handle.
#[derive(Clone)]
pub struct A2ui {
    inner: Arc<Inner>,
}

struct Inner {
    sender: A2uiSender,
    player: OnceLock<echo_screen_server::playback::Player>,
    idle: Duration,
    store: AsyncMutex<store::Store>,
    /// A surface is open, for readers that cannot wait on the store.
    open: AtomicBool,
    trace: Mutex<Option<Trace>>,
    changed: Notify,
    timer_owner: watch::Sender<Option<wakes::TimerOwner>>,
    routes: Mutex<route::Routes>,
    /// Google Maps, while a key is configured: `Map` and `maps_route` are offered.
    maps: Mutex<Option<Arc<maps::Maps>>>,
    /// URLs from connection results this runner turn: never shown as pictures.
    seen: Seen,
    /// The page's camera streams, while the screen serves them.
    camera: OnceLock<Arc<camera_stream::Streams>>,
}

/// The open surface, for a read-back (`generative-ui/get-surface`).
pub struct Shown {
    pub id: String,
    pub components: Vec<Value>,
    pub model: serde_json::Map<String, Value>,
}

/// Why a surface closed (`a2ui.surface {reason}`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Replaced,
    Touch,
    Voice,
    Tool,
    Idle,
    /// Its video or song played to the end.
    Ended,
    /// Its media played for the whole cap.
    MediaCap,
    RenderFailed,
    CrashLoop,
}

impl Reason {
    fn as_str(self) -> &'static str {
        match self {
            Self::Replaced => "replaced",
            Self::Touch => "touch",
            Self::Voice => "voice",
            Self::Tool => "tool",
            Self::Idle => "idle",
            Self::Ended => "ended",
            Self::MediaCap => "media_cap",
            Self::RenderFailed => "render_failed",
            Self::CrashLoop => "crash_loop",
        }
    }
}

impl A2ui {
    #[must_use]
    pub fn new(sender: A2uiSender, idle_seconds: u32) -> Self {
        Self {
            inner: Arc::new(Inner {
                sender,
                player: OnceLock::new(),
                idle: Duration::from_secs(idle_seconds.into()),
                store: AsyncMutex::default(),
                open: AtomicBool::new(false),
                trace: Mutex::new(None),
                changed: Notify::new(),
                timer_owner: watch::channel(None).0,
                routes: Mutex::new(route::Routes::default()),
                maps: Mutex::new(None),
                seen: Seen::default(),
                camera: OnceLock::new(),
            }),
        }
    }

    /// Trace from now on.
    pub fn attach_trace(&self, trace: Trace) {
        *self.inner.trace.lock().unwrap_or_else(PoisonError::into_inner) = Some(trace);
    }

    /// The URLs this runner turn's connection results held; the call's tool
    /// observer fills it and `screen_render` refuses them as pictures.
    #[must_use]
    pub fn seen(&self) -> Seen {
        self.inner.seen.clone()
    }

    /// `a2ui.catalog`: this call is offered the screen tools. A headless
    /// bridge is never offered them, so its trace has no such row.
    pub fn offered(&self) {
        self.trace("a2ui.catalog", json!({ "map": self.maps_offered() }));
    }

    /// A page that draws A2UI (a stream opened with `a2ui=1`) is attached now.
    /// The runner is offered the screen tools only then (design 4.4).
    pub async fn attached(&self) -> bool {
        self.inner.sender.wanted().await
    }

    /// A picture, video, map or other surface covers the screen now.
    #[must_use]
    pub fn surface_open(&self) -> bool {
        self.inner.open.load(Ordering::Relaxed)
    }

    /// The open surface as the page holds it: id, flat components and data model.
    pub async fn shown(&self) -> Option<Shown> {
        let store = self.inner.store.lock().await;
        let open = store.open()?;
        Some(Shown {
            id: open.id().to_owned(),
            components: open
                .components()
                .iter()
                .filter_map(|component| serde_json::to_value(component).ok())
                .collect(),
            model: open.model().clone(),
        })
    }

    /// What a page opening now is replayed, as wire JSON.
    #[cfg(test)]
    pub async fn replay(&self) -> Vec<Value> {
        let store = self.inner.store.lock().await;
        store
            .replay()
            .iter()
            .filter_map(|message| serde_json::to_value(message).ok())
            .collect()
    }

    /// Mark a surface open (or not) without a page: a test's covered screen.
    #[cfg(any(test, feature = "fake"))]
    pub fn cover(&self, open: bool) {
        self.inner.open.store(open, Ordering::Relaxed);
    }

    /// Trace rows are best effort: a full disk never stops the screen.
    fn trace(&self, event: &str, fields: Value) {
        let trace = self.inner.trace.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some(mut trace) = trace {
            let _ = trace.record(event, None, fields);
        }
    }

    /// Send one message with the replay it leaves behind.
    async fn send(&self, store: &store::Store, message: &ServerMessage) {
        let replay = store.replay();
        self.inner.open.store(store.open().is_some(), Ordering::Relaxed);
        self.camera_follow(store, None);
        let augmented = match message {
            ServerMessage::CreateSurface(create) => store.timers.augment(create.clone()),
            _ => None,
        };
        let replay = if matches!(message, ServerMessage::DeleteSurface(_)) {
            &[][..]
        } else {
            &replay
        };
        let _ = self
            .inner
            .sender
            .send(augmented.as_ref().unwrap_or(message), replay)
            .await;
        self.trace(
            "a2ui.sent",
            json!({ "kind": message.kind(), "surface_id": message.surface_id() }),
        );
    }

    /// Keep the replay of a change the page already shows; nothing is sent.
    async fn keep(&self, store: &store::Store) {
        let _ = self.inner.sender.keep(&store.replay()).await;
    }

    /// `a2ui.surface` for the open surface `id` as it is now.
    fn surface_row(&self, store: &store::Store, op: &str, id: &str) {
        let Some(surface) = store.surface(id) else {
            return;
        };
        let mut row = json!({ "op": op, "surface_id": id, "components": surface.counts() });
        if let Some(images) = surface.images() {
            row["images"] = json!(images);
        }
        if let Some(catalog) = surface.catalog() {
            row["catalog_id"] = json!(catalog);
        }
        // What was asked for; the page's `a2ui.page {report: "placed"}` row
        // says where it went.
        if op == "created" {
            row["placement"] = json!(surface.placement().as_str());
        }
        self.trace("a2ui.surface", row);
    }

    /// Replace a video or audio surface with the screen's audio player. Check
    /// under the store lock so a newly displayed card cannot be closed by mistake.
    pub(crate) async fn close_media(&self) {
        let mut store = self.inner.store.lock().await;
        if store.open().is_some_and(store::Surface::plays) {
            self.delete(&mut store, None, Reason::Tool).await;
        }
    }

    /// Delete the open surface (when it is `id`, if given) and tell the page.
    async fn delete(&self, store: &mut store::Store, id: Option<&str>, reason: Reason) -> Option<String> {
        let open = store.open()?.id().to_owned();
        if id.is_some_and(|id| id != open) {
            return None;
        }
        let message = ServerMessage::DeleteSurface(DeleteSurface {
            surface_id: open.clone(),
        });
        store.apply(&message);
        self.camera_follow(store, Some(matches!(reason, Reason::Replaced)));
        self.trace(
            "a2ui.surface",
            json!({ "op": "deleted", "surface_id": open, "reason": reason.as_str() }),
        );
        self.send(store, &message).await;
        if reason != Reason::Replaced {
            self.show_timer_surface(store).await;
        }
        self.inner.changed.notify_one();
        Some(open)
    }

    /// Read the page's messages and close a surface at its deadline (idle,
    /// ended or capped), until the screen server drops its sender.
    pub async fn run(self, mut messages: mpsc::Receiver<ClientMessage>) {
        let mut owners = self.inner.timer_owner.subscribe();
        owners.mark_changed();
        let mut timers = None;
        loop {
            let deadline = self
                .inner
                .store
                .lock()
                .await
                .open()
                .map(|open| open.deadline(self.inner.idle).0);
            tokio::select! {
                message = messages.recv() => match message {
                    Some(message) => self.received(message).await,
                    None => return,
                },
                () = self.inner.changed.notified() => {}
                () = expiry(deadline) => self.expire().await,
                Ok(()) = owners.changed() => {
                    timers = owners.borrow_and_update().clone().map(wakes::TimerWatch::new);
                    self.sync_timers(timers.as_mut()).await;
                }
                () = wakes::timers_changed(timers.as_mut()) => self.sync_timers(timers.as_mut()).await,
            }
        }
    }

    async fn expire(&self) {
        let mut store = self.inner.store.lock().await;
        let expired = store
            .open()
            .map(|open| open.deadline(self.inner.idle))
            .filter(|(deadline, _)| Instant::now() >= *deadline);
        if let Some((_, reason)) = expired {
            self.delete(&mut store, None, reason).await;
        }
    }
}

async fn expiry(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests;
