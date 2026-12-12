//! Route screen actions to the current wake queue, or to idle voice admission.
use super::A2ui;
use crate::bridge_wake::{
    LiveWakes, PendingWake, Settlement, Via, Wake, WakeInbox, WakeMode, WakeOrigin, WakeRefused, admission::Voice,
};
use echo_screen_contract::a2ui::ActionReport;
use serde_json::{Map, Value, json};
use std::sync::{Arc, PoisonError};
use tokio::{sync::watch, task::JoinHandle};

/// A session's first text is at most this many characters (endpoint contract).
const TEXT_MAX: usize = 2000;

pub(super) struct Routes {
    live: LiveWakes,
    voice: Option<Voice>,
    lease: watch::Sender<()>,
    starting: Option<JoinHandle<()>>,
}

impl Default for Routes {
    fn default() -> Self {
        Self {
            live: LiveWakes::default(),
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
    pub fn attach_voice(&self, voice: Voice) {
        let mut routes = self.routes();
        routes.live = voice.live_wakes();
        routes.voice = Some(voice);
    }

    fn routes(&self) -> std::sync::MutexGuard<'_, Routes> {
        self.inner.routes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn route(&self, name: &str, surface: &str, text: String) {
        self.post_screen(text, Some((name.to_owned(), surface.to_owned())));
    }

    /// Embed-refusal notices only reach an open call.
    pub(super) fn notify(&self, _name: &str, _surface: &str, text: String) {
        self.post_screen(text, None);
    }

    fn post_screen(&self, text: String, action: Option<(String, String)>) {
        let notice = action.is_none();
        let mode = if action.is_some() {
            WakeMode::InjectOrStart
        } else {
            WakeMode::InjectOnly
        };
        let wake = Wake {
            origin: WakeOrigin::Screen,
            text,
            params: None,
            speak: false,
            mode,
            loop_id: None,
        };
        let receipt = action.map(|(name, surface)| {
            let weak = Arc::downgrade(&self.inner);
            Box::new(move |wake, outcome| {
                let Some(inner) = weak.upgrade() else { return };
                let a2ui = A2ui { inner };
                match outcome {
                    Settlement::Delivered => a2ui.action_row(&name, &surface, "delegation"),
                    Settlement::SessionEnded => a2ui.start(wake, name, surface),
                    _ => a2ui.action_row(&name, &surface, "refused"),
                }
            }) as Box<dyn FnOnce(Wake, Settlement) + Send>
        });
        let trace = self.inner.trace.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let live = self.routes().live.clone();
        if let Err((reason, mut pending)) = live.enqueue(PendingWake::new(wake, trace, receipt)) {
            if reason == WakeRefused::Busy || notice {
                pending.record(
                    "wake.dropped",
                    json!({"reason": if reason == WakeRefused::Busy { "busy" } else { "no_session" }}),
                );
            }
            pending.resolve(if reason == WakeRefused::NoSession {
                Settlement::SessionEnded
            } else {
                Settlement::Failed
            });
        }
    }

    /// One screen start at a time, through the same admission path as Port OS.
    fn start(&self, wake: Wake, name: String, surface: String) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let mut routes = self.routes();
        let busy = routes.starting.as_ref().is_some_and(|task| !task.is_finished());
        let Some(voice) = routes.voice.clone().filter(|_| !busy) else {
            drop(routes);
            self.action_row(&name, &surface, "refused");
            return;
        };
        let inbox = WakeInbox::new(voice, routes.lease.subscribe(), None);
        let weak = Arc::downgrade(&self.inner);
        routes.starting = Some(runtime.spawn(async move {
            let outcome = match Box::pin(inbox.post(wake)).await {
                Ok(result) if result.via == Via::Start => "new_delegation",
                Ok(_) => "delegation",
                Err(_) => "refused",
            };
            if let Some(inner) = weak.upgrade() {
                A2ui { inner }.action_row(&name, &surface, outcome);
            }
        }));
    }

    #[must_use]
    pub fn inbox(&self) -> crate::bridge_wake::CallInbox {
        crate::bridge_wake::CallInbox::new(self.routes().live.clone())
    }

    /// # Panics
    /// No start is running, or it panicked.
    #[cfg(test)]
    pub async fn finish_start(&self) {
        let task = self.routes().starting.take().unwrap();
        task.await.unwrap();
    }
}
