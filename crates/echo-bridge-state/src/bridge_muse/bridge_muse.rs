//! The in-process Muse link behind the bridge's `AgentBackend` boundary.
//! One link per runtime generation; its pairing is imported by the operator.
use crate::{Error, bridge_trace::Trace};
use echo_agent_api::{AgentBackend, AgentError, Task};
use echo_config::BridgeConfig;
use echo_contracts::{ids::TaskId, task::TaskEvent};
use echo_svc_muse::{ControlledClock, MuseLink, MuseService as _, ServiceError, ServiceState, Status};
use serde_json::json;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{sync::watch, task::JoinHandle};

pub const TOOL: &str = "ask_muse";
/// What the user hears when a Muse task cannot run or report.
pub const UNAVAILABLE: &str = "Muse is unavailable. Please try again.";

/// The private pairing the link owns inside `muse.state_dir`.
pub const PAIRING: &str = "pairing.json";
const TASKS: &str = "tasks.json";

tokio::task_local! {
    /// Muse task time owned by a guarded `--sim-clock` run; absent on a device.
    pub static SIM_CLOCK: ControlledClock;
}

/// Clear withdraws the launch generation's authority even if exec fails.
/// A later save never re-enables that generation.
#[derive(Clone, Default)]
pub struct Access(Arc<AtomicBool>);

impl Access {
    #[must_use]
    pub fn allows(&self) -> bool {
        !self.0.load(Ordering::Acquire)
    }

    pub fn withdraw(&self) {
        self.0.store(true, Ordering::Release);
    }
}

#[must_use]
pub fn tool_spec() -> echo_agent_api::ToolSpec {
    echo_agent_api::ToolSpec {
        name: TOOL.into(),
        description: "Ask Muse to handle the user’s request and report the result.".into(),
        input_schema: serde_json::json!({
            "type":"object",
            "additionalProperties":false,
            "required":["request"],
            "properties":{"request":{"type":"string","minLength":1}}
        }),
    }
}

/// A started link, or the redacted reason this generation has none.
pub struct Muse {
    link: Result<MuseLink, ServiceError>,
    unpaired: AtomicBool,
    watcher: std::sync::Mutex<Option<JoinHandle<()>>>,
}

impl Muse {
    /// Start Muse for a configured `[muse]` section. An absent or unsafe pairing
    /// leaves Muse off with its reason and never stops the bridge.
    /// `local` runs (simulation routes) never fall back to the system roots.
    pub fn open(config: &BridgeConfig, trace: Option<Trace>, local: bool) -> Option<Self> {
        let muse = config.muse.as_ref()?;
        let roots = match muse.ca_file.as_ref() {
            Some(path) => std::fs::read(path).ok(),
            None if local => None,
            None => crate::bridge_mcp::Settings::ca_pem(config)
                .ok()
                .flatten()
                .or_else(system_roots),
        };
        Some(Self::start(&muse.state_dir, roots.as_deref(), trace))
    }

    /// Start the link over `state_dir` with these PEM roots; `None` refuses trust.
    #[must_use]
    pub fn start(state_dir: &Path, roots: Option<&[u8]>, trace: Option<Trace>) -> Self {
        let link = roots.ok_or(ServiceError::TrustUnavailable).and_then(|roots| {
            crate::bridge_private::directory(state_dir).map_err(|_| ServiceError::Storage)?;
            let (pairing, tasks) = (state_dir.join(PAIRING), state_dir.join(TASKS));
            match SIM_CLOCK.try_with(Clone::clone) {
                Ok(clock) => MuseLink::start_controlled(&pairing, &tasks, roots, clock),
                Err(_) => MuseLink::start(&pairing, &tasks, roots),
            }
        });
        let watcher = trace.map(|trace| {
            let status = match &link {
                Ok(link) => link.subscribe(),
                Err(error) => watch::channel((ServiceState::Stopped, Some(*error))).1,
            };
            tokio::spawn(watch_link(status, trace))
        });
        Self {
            link,
            unpaired: AtomicBool::new(false),
            watcher: std::sync::Mutex::new(watcher),
        }
    }

    /// The current link state and the reason the last attempt ended, if any.
    /// An unpair reads as removed at once, before the link has released it.
    pub fn status(&self) -> Status {
        match &self.link {
            _ if self.unpaired.load(Ordering::Acquire) => (ServiceState::PairingRemoved, None),
            Ok(link) => *link.subscribe().borrow(),
            Err(error) => (ServiceState::Stopped, Some(*error)),
        }
    }

    /// Paired: the link started and has not been unpaired by either side.
    pub fn paired(&self) -> bool {
        self.link.is_ok() && self.status().0 != ServiceState::PairingRemoved
    }

    /// Wait up to `limit` for a connecting link to settle, then report its status.
    pub async fn settled(&self, limit: Duration) -> Status {
        if let Ok(link) = &self.link {
            let mut status = link.subscribe();
            let _ = tokio::time::timeout(limit, status.wait_for(|(state, _)| *state != ServiceState::Connecting)).await;
        }
        self.status()
    }

    /// Stop the link and remove its pairing; `stop` waits for the removal.
    pub fn unpair(&self) {
        self.unpaired.store(true, Ordering::Release);
        if let Ok(link) = &self.link {
            link.request_unpair();
        }
    }

    /// Release the link and its pairing lease before the generation ends.
    /// # Errors
    /// Returns `Error::Input` when an unpair could not remove the pairing.
    pub async fn stop(&self) -> Result<(), Error> {
        let result = match &self.link {
            Ok(link) => link.stop().await.map_err(|_| Error::Input),
            Err(_) => Ok(()),
        };
        // The stopped link closes its status channel, so the watcher traces the final state and ends.
        let watcher = self.watcher.lock().ok().and_then(|mut watcher| watcher.take());
        if let Some(watcher) = watcher {
            let _ = watcher.await;
        }
        result
    }
}

impl Drop for Muse {
    fn drop(&mut self) {
        if let Some(watcher) = self.watcher.get_mut().ok().and_then(Option::take) {
            watcher.abort();
        }
    }
}

/// Trace each settled link state with its redacted reason; never tokens or hosts.
async fn watch_link(mut status: watch::Receiver<Status>, mut trace: Trace) {
    loop {
        let (state, error) = *status.borrow_and_update();
        if state != ServiceState::Connecting {
            let state = format!("{state:?}").to_lowercase();
            let reason = error.map(|error| format!("{error:?}").to_lowercase());
            if trace
                .record("muse.link", None, json!({"state":state,"reason":reason}))
                .is_err()
            {
                return;
            }
        }
        if status.changed().await.is_err() {
            return;
        }
    }
}

fn system_roots() -> Option<Vec<u8>> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let mut pem = String::new();
    for certificate in rustls_native_certs::load_native_certs().certs {
        pem.push_str("-----BEGIN CERTIFICATE-----\n");
        pem.push_str(&STANDARD.encode(certificate.as_ref()));
        pem.push_str("\n-----END CERTIFICATE-----\n");
    }
    (!pem.is_empty()).then(|| pem.into_bytes())
}

impl AgentBackend for Muse {
    async fn submit(&self, task: Task) -> Result<TaskId, AgentError> {
        let link = self.link.as_ref().map_err(|_| AgentError::UnscriptedTask)?;
        if !self.paired() {
            return Err(AgentError::UnscriptedTask);
        }
        link.submit(task).await.map_err(|_| AgentError::UnscriptedTask)
    }

    async fn next_event(&self, id: &TaskId) -> Option<TaskEvent> {
        match self.link.as_ref().ok()?.next_event(id).await {
            Ok(event) => event,
            Err(ServiceError::UnknownTask) => None,
            Err(_) => Some(TaskEvent::Failed {
                task_id: id.clone(),
                retryable: false,
                message: UNAVAILABLE.into(),
            }),
        }
    }

    async fn cancel(&self, id: &TaskId) -> Result<(), AgentError> {
        let link = self.link.as_ref().map_err(|_| AgentError::UnknownTask)?;
        link.cancel(id).await.map_err(|error| match error {
            ServiceError::UnknownTask => AgentError::UnknownTask,
            _ => AgentError::UnscriptedTask,
        })
    }
}

#[cfg(test)]
mod tests;
