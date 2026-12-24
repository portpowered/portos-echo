//! What every connections owner of one bridge shares. A call has its own owner
//! and so does the Settings page; the board shows each the other's waiting
//! sign-in, carries the page's sign-ins to the voice's hand-off, and keeps the
//! last states Codex reported.
use super::super::owner::Connections;
use echo_config::SettingsConnection;
use echo_screen_contract::settings_v2::{ConnectionSigninV2, ConnectionStatusV2};
use std::{
    collections::BTreeMap,
    future::Future,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{
    sync::{Notify, watch},
    time::Instant,
};

/// How often reading the page may ask Codex for its servers' states.
const LOOK_EVERY: Duration = Duration::from_secs(10);

tokio::task_local! {
    static CURRENT: ConnectionBoard;
}

/// One bridge's board. No `Debug`: a waiting sign-in holds its URL.
#[derive(Clone)]
pub struct ConnectionBoard(Arc<Shared>);

struct Shared {
    state: watch::Sender<State>,
    /// Counts stored and removed secrets; Codex sees them after a restart.
    secrets: watch::Sender<u64>,
    /// Counts the page's changes to the saved list, for a running call.
    lists: watch::Sender<u64>,
    /// Counts the page's reads, for a running call to ask Codex again.
    looks: watch::Sender<u64>,
    /// Makes the owner of a sign-in with no call open; the desk leaves it here.
    maker: OnceLock<Maker>,
}

type Maker = Box<dyn Fn() -> Connections + Send + Sync>;

#[derive(Default)]
struct State {
    waiting: Option<Posting>,
    queued: Option<SettingsConnection>,
    message: Option<String>,
    observed: BTreeMap<String, ConnectionStatusV2>,
    looked: Option<Instant>,
}

struct Posting {
    id: String,
    card: ConnectionSigninV2,
    cancel: Arc<Notify>,
}

/// A sign-in on the board; dropping it takes the sign-in down.
pub(crate) struct Posted {
    board: ConnectionBoard,
    id: String,
    cancel: Arc<Notify>,
}

impl Posted {
    /// The Settings page cancelled this sign-in.
    pub(crate) async fn cancelled(&self) {
        self.cancel.notified().await;
    }
}

impl Drop for Posted {
    fn drop(&mut self) {
        self.board.0.state.send_if_modified(|state| {
            let ours = state.waiting.take_if(|waiting| waiting.id == self.id);
            ours.is_some()
        });
    }
}

impl Default for ConnectionBoard {
    fn default() -> Self {
        Self(Arc::new(Shared {
            state: watch::Sender::default(),
            secrets: watch::Sender::default(),
            lists: watch::Sender::default(),
            looks: watch::Sender::default(),
            maker: OnceLock::new(),
        }))
    }
}

impl ConnectionBoard {
    /// The board of the bridge this task runs in; a new one outside of any.
    pub(crate) fn current() -> Self {
        CURRENT.try_with(Clone::clone).unwrap_or_default()
    }

    /// Run a future whose connections owners share this board.
    pub async fn scope<F: Future>(&self, work: F) -> F::Output {
        CURRENT.scope(self.clone(), work).await
    }

    /// Show a sign-in. `None` when another owner's already waits.
    pub(crate) fn post(&self, id: &str, card: ConnectionSigninV2) -> Option<Posted> {
        let cancel = Arc::new(Notify::new());
        let posted = self.0.state.send_if_modified(|state| {
            if state.waiting.is_some() {
                return false;
            }
            state.message = None;
            state.waiting = Some(Posting {
                id: id.to_owned(),
                card,
                cancel: Arc::clone(&cancel),
            });
            true
        });
        posted.then(|| Posted {
            board: self.clone(),
            id: id.to_owned(),
            cancel,
        })
    }

    pub(crate) fn card(&self) -> Option<ConnectionSigninV2> {
        self.0
            .state
            .borrow()
            .waiting
            .as_ref()
            .map(|waiting| waiting.card.clone())
    }

    /// Whether a sign-in waits, or is about to, other than the attempt `own`.
    pub(crate) fn busy(&self, own: Option<&str>) -> bool {
        let state = self.0.state.borrow();
        state.queued.is_some()
            || state
                .waiting
                .as_ref()
                .is_some_and(|waiting| Some(waiting.id.as_str()) != own)
    }

    /// Give up the waiting sign-in and a queued one, whoever holds them.
    /// `name` limits this to one connection's.
    pub(crate) fn cancel(&self, name: Option<&str>) {
        let of = |other: &str| name.is_none_or(|name| name == other);
        self.0.state.send_modify(|state| {
            state.queued.take_if(|entry| of(&entry.name));
            if let Some(waiting) = state.waiting.as_ref().filter(|waiting| of(&waiting.card.name)) {
                waiting.cancel.notify_one();
            }
        });
    }

    /// Leave a sign-in for the voice's hand-off, which has an app server for it.
    pub(crate) fn queue(&self, entry: SettingsConnection) {
        self.0.state.send_modify(|state| {
            state.message = None;
            state.queued = Some(entry);
        });
    }

    pub(crate) fn offer(&self, maker: Maker) {
        let _ = self.0.maker.set(maker);
    }

    pub(crate) fn owner(&self) -> Option<Connections> {
        let mut owner = self.0.maker.get()?();
        owner.board = self.clone();
        Some(owner)
    }

    /// Drop a queued sign-in that never got its app server.
    pub fn give_up(&self) {
        if self.take_queued().is_some() {
            self.say(Some("The sign-in could not start. Try again.".into()));
        }
    }

    pub(crate) fn queued(&self) -> Option<String> {
        self.0.state.borrow().queued.as_ref().map(|entry| entry.name.clone())
    }

    pub(crate) fn take_queued(&self) -> Option<SettingsConnection> {
        let mut taken = None;
        self.0.state.send_if_modified(|state| {
            taken = state.queued.take();
            taken.is_some()
        });
        taken
    }

    /// Wait until a sign-in is queued for the voice's hand-off.
    pub async fn requested(&self) {
        let mut state = self.0.state.subscribe();
        // The board holds the sender, so waiting ends only with a queued sign-in.
        let _ = state.wait_for(|state| state.queued.is_some()).await;
    }

    /// Why the last attempt failed, in words for the page.
    pub(crate) fn say(&self, message: Option<String>) {
        self.0.state.send_modify(|state| state.message = message);
    }

    pub(crate) fn message(&self) -> Option<String> {
        self.0.state.borrow().message.clone()
    }

    pub(crate) fn observe(&self, observed: BTreeMap<String, ConnectionStatusV2>) {
        self.0.state.send_modify(|state| state.observed = observed);
    }

    pub(crate) fn observed(&self, name: &str) -> Option<ConnectionStatusV2> {
        self.0.state.borrow().observed.get(name).copied()
    }

    /// What Codex said about `name` no longer holds.
    pub(crate) fn unobserve(&self, name: &str) {
        self.0.state.send_modify(|state| {
            state.observed.remove(name);
        });
    }

    /// A secret was stored or removed, so Codex's environment is out of date.
    pub(crate) fn secrets_changed(&self) {
        self.0.secrets.send_modify(|count| *count += 1);
    }

    /// Notifies on every stored or removed secret from now on.
    #[must_use]
    pub fn secrets(&self) -> watch::Receiver<u64> {
        self.0.secrets.subscribe()
    }

    /// The page changed the saved list; a running call renders it again.
    pub(crate) fn list_changed(&self) {
        self.0.lists.send_modify(|count| *count += 1);
    }

    /// The page was read; a running call asks Codex for its servers' states.
    pub(crate) fn look(&self) {
        let now = Instant::now();
        let due = self.0.state.send_if_modified(|state| {
            let due = state.looked.is_none_or(|looked| now >= looked + LOOK_EVERY);
            if due {
                state.looked = Some(now);
            }
            due
        });
        if due {
            self.0.looks.send_modify(|count| *count += 1);
        }
    }

    pub(crate) fn watch(&self) -> BoardWatch {
        BoardWatch {
            lists: self.0.lists.subscribe(),
            looks: self.0.looks.subscribe(),
        }
    }
}

/// What the Settings page wants of a running call.
pub(crate) struct BoardWatch {
    lists: watch::Receiver<u64>,
    looks: watch::Receiver<u64>,
}

impl BoardWatch {
    /// Wait for the page: whether the saved list has to be rendered again.
    pub(crate) async fn wanted(&mut self) -> bool {
        tokio::select! {
            biased;
            Ok(()) = self.lists.changed() => true,
            Ok(()) = self.looks.changed() => false,
            else => std::future::pending().await,
        }
    }
}
