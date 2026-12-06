//! What a voice call's tool session is wired to: the run owner's session
//! requests, the daily budget, Muse and the screen's agent actions.
use super::{MuseTool, ToolSession};
use crate::{
    Error,
    bridge_a2ui::{Action, CallInbox},
};
use echo_agent_api::ToolHost;
use echo_media::MediaPeer;
use std::sync::Arc;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{mpsc, oneshot, watch},
    time::{Duration, Instant},
};

/// How long the app server has to take a screen action's text.
const SCREEN_TEXT_WAIT: Duration = Duration::from_secs(5);

/// Validated bridge-owned session control; raw arguments never leave the host.
/// `Invalid` carries rejected arguments for the named builtin (`end` for
/// `end_session`), so the controller still writes the receipt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionCommand {
    Extend(u64),
    End,
    Invalid { end: bool },
}

/// One admitted session tool invocation. Only the run controller answers it;
/// a dropped request fails the tool instead of reporting success.
pub struct SessionRequest {
    pub command: SessionCommand,
    pub key: String,
    pub run: Option<Arc<()>>,
    pub reply: oneshot::Sender<echo_agent_api::ToolResult>,
}

/// Daily accounting shared by every clone across call generations. The count
/// lives in World's tools reducer; this handle keeps only the UTC-day source.
#[derive(Clone)]
pub struct ToolBudget {
    counter: crate::bridge_world::BudgetPort,
    utc_day: Arc<dyn Fn() -> Result<u64, Error> + Send + Sync>,
}

impl ToolBudget {
    #[must_use]
    pub fn new(cap: u64, utc_day: impl Fn() -> Result<u64, Error> + Send + Sync + 'static) -> Self {
        Self {
            counter: crate::bridge_world::BudgetPort::open(cap),
            utc_day: Arc::new(utc_day),
        }
    }

    /// The World holding this budget; the call's tool session steps it too.
    pub(crate) fn world(&self) -> Arc<crate::bridge_world::Controller> {
        self.counter.world()
    }

    /// Check before opening a Live call, without spending a turn allowance.
    /// # Errors
    /// Clock failure or exhausted UTC-day allowance.
    pub fn check_call(&self) -> Result<(), Error> {
        let day = (self.utc_day)()?;
        self.counter.check(day).then_some(()).ok_or(Error::Unavailable)
    }

    /// Admit before a bridge-initiated turn, or interrupt an observed automatic turn.
    /// # Errors
    /// Clock failure or exhausted UTC-day allowance.
    pub fn admit_turn(&self) -> Result<(), Error> {
        let day = (self.utc_day)()?;
        self.counter.admit(day).then_some(()).ok_or(Error::Unavailable)
    }
}

/// The run owner's side of one production tool session.
pub(crate) struct SessionWiring {
    pub(crate) requests: mpsc::Receiver<SessionRequest>,
    pub(crate) run: watch::Sender<Option<Arc<()>>>,
    pub(crate) skills_enabled: bool,
    pub(crate) muse: Option<MuseTool>,
    /// The screen's agent actions for this call; none without a screen.
    pub(crate) screen: Option<CallInbox>,
    /// The connection tools' owner; none without a home.
    pub(crate) connections: Option<crate::bridge_connections::ConnectionWiring>,
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: MediaPeer, H: ToolHost + 'static> ToolSession<'_, '_, R, W, P, H> {
    pub(crate) fn wired(mut self, wiring: SessionWiring) -> Self {
        self.skills_enabled = wiring.skills_enabled;
        self.muse = wiring.muse;
        self.screen = wiring.screen;
        self.connections = wiring
            .connections
            .map(|connections| crate::bridge_connections::ConnectionDriver::new(connections, self.thread.clone()));
        self.with_session(wiring.requests, wiring.run)
    }

    /// Append a screen action's text to the running call; the app server's
    /// reply is read by the call's own event loop. Refused, it starts a session.
    pub(super) fn deliver(&mut self, action: Action) {
        let Some(inbox) = &self.screen else {
            return;
        };
        match self
            .port
            .queue_endpoint_text(&action.text, Instant::now() + SCREEN_TEXT_WAIT)
        {
            Ok(()) => inbox.delivered(&action),
            Err(_) => inbox.reroute(action),
        }
    }
}

/// The next screen action for this call; pending without a screen.
pub(super) async fn screen_action(screen: &mut Option<CallInbox>) -> Action {
    match screen {
        Some(inbox) => inbox.recv().await,
        None => std::future::pending().await,
    }
}
