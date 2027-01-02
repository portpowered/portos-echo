//! Opt-in Port OS commands share the screen's serialized Settings owner.
//! A link owns its requests. Dropping a command before admission cancels it.
use super::{GrantView, Restart, SettingsHost, commit};
use crate::{bridge_endpoint::commands, bridge_trace::Trace};
use echo_bridge_host::prompts;
use echo_contracts::endpoint::{
    FrameHeader, Reply, Report,
    capability::RouteInterface,
    configuration::{
        self as config, Configuration, GetConfiguration, GetInstructions, Instructions, ResetInstructions,
        RuntimePatch, RuntimeValues, SetInstructions, Target, UpdateConfiguration,
    },
};
use echo_screen_contract::{
    settings_v1::{LinkStatusV1, PromptSaveV1, SettingsVersionV1},
    settings_v2::{CodexPatchV2, LivePatchV2, SettingsFieldsV2, SettingsPatchV2, SettingsVersionV2},
};
use echo_screen_server::{PromptKind, SettingsOperation, SettingsReply};
use portos_device::Command;
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::{Instant, timeout_at},
};

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "INVALID_REQUEST";
const UNAVAILABLE: &str = "NOT_READY";
const STALE: &str = "STALE_CONFIGURATION";

pub(in crate::bridge_endpoint) struct Port(mpsc::Sender<Request>);

pub(in crate::bridge_endpoint) struct Request {
    name: &'static str,
    body: Value,
    lease: watch::Receiver<()>,
    deadline: Instant,
    answer: oneshot::Sender<(Reply, Option<AfterReply>)>,
}

pub(in crate::bridge_endpoint) fn channel(
    endpoint: &echo_config::PortosEndpoint,
) -> (Option<Port>, mpsc::Receiver<Request>) {
    let (send, requests) = mpsc::channel(config::COMMANDS.len());
    (endpoint.remote_configuration.then_some(Port(send)), requests)
}

/// Only contract command names reach the trace.
pub(in crate::bridge_endpoint) fn name(header: &FrameHeader) -> Option<&'static str> {
    if header.interface() != Some(config::INTERFACE) {
        return None;
    }
    config::COMMANDS.into_iter().find(|&name| header.name == name)
}

impl Port {
    pub(in crate::bridge_endpoint) fn interface(&self) -> Option<RouteInterface> {
        (!self.0.is_closed()).then(|| RouteInterface::new(config::INTERFACE, None))
    }

    pub(in crate::bridge_endpoint) async fn reply(
        &self,
        command: Command,
        name: &'static str,
        trace: Option<&Trace>,
    ) -> (Report, Option<AfterReply>) {
        let (answer, receive) = oneshot::channel();
        let request = Request {
            name,
            body: command.body,
            lease: command.lease,
            deadline: command.deadline,
            answer,
        };
        let (reply, restart) = if self.0.try_send(request).is_ok() {
            match timeout_at(command.deadline, receive).await {
                Ok(Ok(answer)) => answer,
                Ok(Err(_)) => (Reply::refused(UNAVAILABLE), None),
                Err(_) => (Reply::refused("TIMEOUT"), None),
            }
        } else {
            (Reply::refused(UNAVAILABLE), None)
        };
        commands::audit(trace, name, reply.code(), command.received);
        (Report::reply(&command.header.id, reply), restart)
    }
}

/// A committed change must signal the next idle restart even if the link
/// disappears. Normally let the bounded reply finish before waking the owner.
pub(in crate::bridge_endpoint) struct AfterReply(Restart);

impl Drop for AfterReply {
    fn drop(&mut self) {
        self.0.request();
    }
}

impl Request {
    pub(super) fn commit(
        self,
        host: &mut SettingsHost,
        restart: &Restart,
        trace: Option<&mut Trace>,
        link: LinkStatusV1,
    ) {
        let endpoint = &host.effective().portos_endpoint;
        if self.answer.is_closed()
            || self.deadline <= Instant::now()
            || !matches!(self.lease.has_changed(), Ok(false))
            || !endpoint.remote_configuration
            || !endpoint.enabled_when(link == LinkStatusV1::Linked)
        {
            return;
        }
        let deferred = Restart::default();
        let mut edit = Edit {
            host,
            restart: &deferred,
            trace,
            link,
        };
        let reply = edit.execute(self.name, self.body).unwrap_or_else(Reply::refused);
        let after = deferred.pending().then(|| AfterReply(restart.clone()));
        let _ = self.answer.send((reply, after));
    }
}

struct Edit<'a> {
    host: &'a mut SettingsHost,
    restart: &'a Restart,
    trace: Option<&'a mut Trace>,
    link: LinkStatusV1,
}

impl Edit<'_> {
    fn execute(&mut self, name: &str, body: Value) -> Result<Reply> {
        if !body.is_object() || body.get("target").is_some_and(|target| !target.is_string()) {
            return Err(INVALID);
        }
        match name {
            config::GET_INSTRUCTIONS => {
                let GetInstructions { target } = decode(body)?;
                self.instructions(target, None)
            }
            config::SET_INSTRUCTIONS => {
                let SetInstructions {
                    target,
                    expected_revision,
                    text,
                } = decode(body)?;
                self.instructions(target, Some((expected_revision, text)))
            }
            config::RESET_INSTRUCTIONS => {
                let ResetInstructions {
                    target,
                    expected_revision,
                } = decode(body)?;
                let default = match target {
                    Target::Voice => echo_config::LIVE_INSTRUCTIONS,
                    Target::Runner => echo_config::RUNNER_INSTRUCTIONS,
                };
                self.instructions(target, Some((expected_revision, default.into())))
            }
            config::GET_CONFIGURATION => {
                let GetConfiguration {} = decode(body)?;
                self.configuration(None)
            }
            config::UPDATE_CONFIGURATION if body.get("changes").is_some_and(Value::is_object) => {
                self.configuration(Some(decode(body)?))
            }
            _ => Err(INVALID),
        }
    }

    fn save(&mut self, operation: SettingsOperation) -> Result<()> {
        let grant = (self.link, GrantView::default(), None);
        match commit(self.host, self.restart, self.trace.as_deref_mut(), operation, grant) {
            SettingsReply::Saved(_) | SettingsReply::SavedV2(_) => Ok(()),
            SettingsReply::Invalid(_) | SettingsReply::InvalidV2(_) => Err(INVALID),
            _ => Err(UNAVAILABLE),
        }
    }

    fn instructions(&mut self, target: Target, replace: Option<(String, String)>) -> Result<Reply> {
        // The prompt tool can also edit these files. Compare and publish under
        // its lock, without copying the other prompt or any account material.
        let home = self.host.effective().home.as_ref().ok_or(UNAVAILABLE)?.dir.clone();
        prompts::with_base(&home, target.as_str(), |mut text| {
            let mut revision = fingerprint(target.as_str(), text.as_bytes());
            if let Some((expected, replacement)) = replace {
                check_revision(&revision, &expected)?;
                let kind = match target {
                    Target::Voice => PromptKind::Voice,
                    Target::Runner => PromptKind::Runner,
                };
                let prompt = PromptSaveV1 {
                    version: SettingsVersionV1,
                    text: replacement.clone(),
                };
                self.save(SettingsOperation::Prompt(kind, prompt))?;
                text = replacement;
                revision = fingerprint(target.as_str(), text.as_bytes());
            }
            Ok(Reply::Instructions(Box::new(Instructions { target, text, revision })))
        })
        .map_err(|_| UNAVAILABLE)?
    }

    fn configuration(&mut self, update: Option<UpdateConfiguration>) -> Result<Reply> {
        let mut snapshot = configuration(self.host)?;
        if let Some(update) = update {
            check_revision(&snapshot.revision, &update.expected_revision)?;
            // Live ignores the local camera stream setting. Switching protocols
            // remotely must not silently turn that stream on.
            if self.host.effective().vision.stream
                && snapshot.runtime.protocol == "live"
                && update.changes.protocol.as_deref() == Some("realtime")
            {
                return Err(INVALID);
            }
            self.save(SettingsOperation::SaveV2(settings_patch(update.changes)?))?;
            snapshot = configuration(self.host)?;
        }
        Ok(Reply::Configuration(Box::new(snapshot)))
    }
}

fn decode<T: DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value).map_err(|_| INVALID)
}

fn check_revision(current: &str, expected: &str) -> Result<()> {
    if expected.len() != 64 || !expected.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(INVALID);
    }
    if current == expected { Ok(()) } else { Err(STALE) }
}

/// Separate revisions for the two prompt destinations and the runtime.
fn fingerprint(resource: &str, bytes: &[u8]) -> String {
    hex::encode(
        Sha256::new()
            .chain_update(resource)
            .chain_update([0])
            .chain_update(bytes)
            .finalize(),
    )
}

fn configuration(host: &SettingsHost) -> Result<Configuration> {
    let config = host.effective();
    let runtime = RuntimeValues {
        protocol: config.live.protocol.as_str().into(),
        realtime_model: config.live.realtime_model.clone(),
        realtime_voice: config.live.realtime_voice.clone(),
        realtime_effort: config.live.realtime_effort.clone(),
        delegate_model: config.codex_model().unwrap_or_default().into(),
        delegate_effort: config.codex.delegate_effort.clone().unwrap_or_default(),
        delegate_speed: config.codex.delegate_speed.as_str().into(),
        web_search: config.codex.web_search.as_str().into(),
    };
    let revision = fingerprint("runtime", &serde_json::to_vec(&runtime).map_err(|_| UNAVAILABLE)?);
    Ok(Configuration {
        runtime,
        revision,
        restart_pending: host.restart_pending(),
    })
}

/// Only these eight fields can reach the regular Settings V2 validator.
fn settings_patch(patch: RuntimePatch) -> Result<SettingsPatchV2> {
    if patch.is_empty() || !valid_delegate(&patch) {
        return Err(INVALID);
    }
    let live = LivePatchV2 {
        protocol: choice(patch.protocol)?,
        realtime_model: patch.realtime_model,
        realtime_voice: patch.realtime_voice,
        realtime_effort: patch.realtime_effort,
        vision_stream: None,
    };
    let codex = CodexPatchV2 {
        web_search: choice(patch.web_search)?,
        delegate_model: patch.delegate_model,
        delegate_effort: patch.delegate_effort,
        delegate_speed: choice(patch.delegate_speed)?,
        ..CodexPatchV2::default()
    };
    let settings = SettingsFieldsV2 {
        live: (live != LivePatchV2::default()).then_some(live),
        codex: (codex != CodexPatchV2::default()).then_some(codex),
        ..SettingsFieldsV2::default()
    };
    Ok(SettingsPatchV2 {
        version: SettingsVersionV2,
        settings,
    })
}

fn choice<T: DeserializeOwned>(value: Option<String>) -> Result<Option<T>> {
    value.map(|value| decode(Value::String(value))).transpose()
}

// An empty override restores the default, as on the local Settings screen.
fn valid_delegate(patch: &RuntimePatch) -> bool {
    patch.delegate_model.as_deref().is_none_or(|model| {
        model.len() <= 64
            && model
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    }) && matches!(
        patch.delegate_effort.as_deref(),
        None | Some("" | "none" | "minimal" | "low" | "medium" | "high" | "xhigh")
    )
}

#[cfg(test)]
#[path = "remote_tests.rs"]
mod tests;
