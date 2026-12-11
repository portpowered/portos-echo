//! Where an agent action goes (design 4.4, amended 2026-12-03). The Live model
//! has no function tools and Codex no turn steering, so an action reaches a
//! model as user text: appended to the running call while a run is open
//! (`delegation`), or as the first text of a new session through the voice
//! owner's start (`new_delegation`). A busy or refused start is `refused`.
use super::A2ui;
use crate::bridge_endpoint::voice::Voice;
use echo_contracts::endpoint::{Reply, StartSession, WhenActive};
use echo_screen_contract::a2ui::ActionReport;
use serde_json::{Map, Value};
use std::sync::PoisonError;
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
};

/// A session's first text is at most this many characters (endpoint contract).
const TEXT_MAX: usize = 2000;

/// One agent action, ready for a model.
pub(crate) struct Action {
    name: String,
    surface: String,
    pub(crate) text: String,
    /// A note for the running call only: it never starts a session.
    notice: bool,
}

pub(super) struct Routes {
    call: Option<(u64, mpsc::Sender<Action>)>,
    next: u64,
    voice: Option<Voice>,
    lease: watch::Sender<()>,
    starting: Option<JoinHandle<()>>,
}

impl Default for Routes {
    fn default() -> Self {
        Self {
            call: None,
            next: 0,
            voice: None,
            lease: watch::channel(()).0,
            starting: None,
        }
    }
}

impl Drop for Routes {
    fn drop(&mut self) {
        if let Some(task) = self.starting.take() {
            task.abort();
        }
    }
}

/// The text a model reads: the action, its surface, its context and the
/// surface's data model. A model too large for one text is left out.
pub(super) fn text(action: &ActionReport, model: &Map<String, Value>) -> String {
    let context = Value::Object(action.context.clone()).to_string();
    let data = Value::Object(model.clone()).to_string();
    let head = format!("Screen action {} on surface {}.", action.name, action.surface_id);
    let full = format!("{head} Context: {context}. Screen data: {data}");
    if full.chars().count() <= TEXT_MAX {
        return full;
    }
    let short = format!("{head} Context: {context}. Screen data: too large to include.");
    if short.chars().count() <= TEXT_MAX {
        return short;
    }
    format!("{head} Context and screen data: too large to include.")
}

impl A2ui {
    /// The voice owner that starts sessions; absent, an action with no call is refused.
    pub(crate) fn attach_voice(&self, voice: Voice) {
        self.routes().voice = Some(voice);
    }

    fn routes(&self) -> std::sync::MutexGuard<'_, Routes> {
        self.inner.routes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn route(&self, name: &str, surface: &str, text: String) {
        let action = Action {
            name: name.into(),
            surface: surface.into(),
            text,
            notice: false,
        };
        let action = match &self.routes().call {
            Some((_, call)) => match call.try_send(action) {
                Ok(()) => return,
                Err(mpsc::error::TrySendError::Full(action) | mpsc::error::TrySendError::Closed(action)) => action,
            },
            None => action,
        };
        self.start(action);
    }

    /// Tell the running call, if there is one, what the screen could not do.
    pub(super) fn notify(&self, name: &str, surface: &str, text: String) {
        if let Some((_, call)) = &self.routes().call {
            let _ = call.try_send(Action {
                name: name.into(),
                surface: surface.into(),
                text,
                notice: true,
            });
        }
    }

    /// Start a session whose first text is the action. One start at a time.
    /// A notice only ever goes to a running call.
    fn start(&self, action: Action) {
        if action.notice {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let mut routes = self.routes();
        let busy = routes.starting.as_ref().is_some_and(|task| !task.is_finished());
        let Some(voice) = routes.voice.clone().filter(|_| !busy) else {
            drop(routes);
            self.action_row(&action.name, &action.surface, "refused");
            return;
        };
        let lease = routes.lease.subscribe();
        let a2ui = self.clone();
        routes.starting = Some(runtime.spawn(async move {
            let payload = StartSession {
                initial_text: Some(action.text),
                listen: false,
                reason: "screen action".into(),
                context: None,
                when_active: WhenActive::Deliver,
            };
            let outcome = match voice.start_for_screen(payload, lease).await {
                Reply::StartSession(_) => "new_delegation",
                _ => "refused",
            };
            a2ui.action_row(&action.name, &action.surface, outcome);
        }));
    }

    /// An inbox for one call; it takes actions only while a run is bound.
    pub(crate) fn inbox(&self) -> CallInbox {
        let mut routes = self.routes();
        routes.next += 1;
        let (sender, receiver) = mpsc::channel(4);
        CallInbox {
            a2ui: self.clone(),
            id: routes.next,
            sender,
            receiver,
        }
    }
}

/// One call's share of the routes. The call takes actions while a run is
/// open; when the run ends, what it did not take starts a new session.
pub(crate) struct CallInbox {
    a2ui: A2ui,
    id: u64,
    sender: mpsc::Sender<Action>,
    receiver: mpsc::Receiver<Action>,
}

impl CallInbox {
    pub(crate) fn bind(&mut self, open: bool) {
        {
            let mut routes = self.a2ui.routes();
            if open {
                routes.call = Some((self.id, self.sender.clone()));
            } else if routes.call.as_ref().is_some_and(|(id, _)| *id == self.id) {
                routes.call = None;
            }
        }
        if !open {
            while let Ok(action) = self.receiver.try_recv() {
                self.a2ui.start(action);
            }
        }
    }

    /// The next action for this call; pending while there is none.
    pub(crate) async fn recv(&mut self) -> Action {
        match self.receiver.recv().await {
            Some(action) => action,
            None => std::future::pending().await,
        }
    }

    /// The call appended the action's text.
    pub(crate) fn delivered(&self, action: &Action) {
        if action.notice {
            return;
        }
        self.a2ui.action_row(&action.name, &action.surface, "delegation");
    }

    /// The call could not take the action: start a session for it instead.
    pub(crate) fn reroute(&self, action: Action) {
        self.a2ui.start(action);
    }

    /// What the screen shows now, while a page that draws A2UI is attached,
    /// with the voice's note while it shows a camera's live view.
    pub(crate) async fn screen_now(&self) -> Option<String> {
        if !self.a2ui.attached().await {
            return None;
        }
        let now = self.a2ui.screen_now().await;
        // A live camera view: a question about what it sees goes to the runner.
        Some(match self.a2ui.camera_shown().await {
            Some(camera) => format!(
                "{now}. {}",
                super::camera_stream::voice_note(&camera).trim_end_matches('.')
            ),
            None => now,
        })
    }
}

impl Drop for CallInbox {
    fn drop(&mut self) {
        self.bind(false);
    }
}
