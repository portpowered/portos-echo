//! Runtime-owned dispatch: no detached transactions survive the voice owner.
use super::settings_connections::PageConnections;
use crate::bridge_settings::account_voice::{self, AccountVoice};
use crate::bridge_settings::openai_account::Account;
use crate::bridge_settings::{
    SettingsError, SettingsHost, portos_permissions::PortosPermissions, settings_restart::Restart,
};
use crate::{bridge_endpoint, bridge_mcp::Grant};
use echo_config::EffectiveConfig;
use echo_mcp_auth::GrantStatus;
use echo_screen_contract::{
    settings_v1::{LinkStatusV1, PromptTextsV1, SettingsErrorV1, SettingsVersionV1},
    settings_v2::{PortosChallengeV2, PortosOperationStateV2, PortosOperationV2, SettingsErrorV2, SettingsVersionV2},
};
use echo_screen_server::{SettingsOperation, SettingsReply, SettingsRequest, settings_channel};
use std::{future::Future, pin::Pin, sync::Arc};
use tokio::sync::mpsc;

/// One serialized host and one restart request per service generation.
/// The caller must still await resource cleanup and arbitrate shutdown/kill
/// before attempting exec. Completion here is never proof of replacement.
pub struct SettingsService {
    host: Box<SettingsHost>,
    inbox: mpsc::Receiver<SettingsRequest>,
    restart: Restart,
    trace: Option<crate::bridge_trace::Trace>,
    account: Option<Account>,
    endpoint: Option<(bridge_endpoint::Runtime, bridge_endpoint::Control)>,
    /// Why this generation has no endpoint runtime, traced if Settings enables it.
    unconfigured: Option<&'static str>,
}

/// Accepted state survives resource cleanup without reopening the home. A
/// failed exec may remount it alongside the unchanged active configuration.
pub struct SettingsCompletion {
    pub restart_requested: bool,
    pub host: Box<SettingsHost>,
}

#[derive(Default)]
struct GrantView {
    status: GrantStatus,
    operation: Option<(PortosOperationStateV2, Option<PortosChallengeV2>)>,
}

impl GrantView {
    async fn read(owner: Option<&Grant>, snapshot: bool) -> Self {
        if let Some(owner) = owner.filter(|_| snapshot) {
            // Sample the receipt before the grant. A terminal receipt implies
            // the subsequent read can observe the committed grant.
            let operation = Some(owner.screen_operation());
            let status = owner.grant_status().await;
            return Self { status, operation };
        }
        Self::default()
    }

    fn for_owner(self, previous: Option<&Arc<Grant>>, current: Option<&Arc<Grant>>) -> Self {
        if previous
            .zip(current)
            .is_some_and(|(before, now)| Arc::ptr_eq(before, now))
        {
            self
        } else {
            Self::default()
        }
    }
}

impl SettingsService {
    /// The endpoint's snapshots use the screen's camera exchange, and its mute
    /// where that cuts the camera.
    #[cfg(target_os = "android")]
    #[must_use]
    pub fn with_screen_camera(
        mut self,
        camera: Option<echo_screen_server::Camera>,
        muted: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Self {
        if let Some(((runtime, _), exchange)) = self.endpoint.as_mut().zip(camera) {
            let mute = muted
                .map(crate::bridge_camera::Mute::for_this_board)
                .unwrap_or_default();
            runtime.bind_camera(exchange, self.host.effective().camera.id.clone(), mute);
        }
        self
    }

    /// The endpoint answers the screen's generative-ui and expression commands
    /// through the same A2UI surface and faces the voice agent uses.
    #[must_use]
    pub fn with_screen_commands(mut self, commands: impl FnOnce() -> bridge_endpoint::ScreenCommands) -> Self {
        if let Some((runtime, _)) = self.endpoint.as_mut() {
            runtime.bind_screen(commands());
        }
        self
    }

    /// Retain the original base and accepted overlay from a single startup read.
    /// Prompt texts must be the already admitted runtime cache, not a second read.
    ///
    /// # Errors
    /// Refuses unavailable home, invalid config or inadmissible prompt texts.
    pub fn open(
        config: EffectiveConfig,
        prompts: PromptTextsV1,
    ) -> Result<(Self, mpsc::Sender<SettingsRequest>), SettingsError> {
        let warnings = config
            .warning
            .into_iter()
            .chain(config.deprecations)
            .map(|error| error.to_string())
            .collect();
        let host = SettingsHost::open(config.base, config.overlay, prompts, warnings)?;
        Ok(Self::resume(Box::new(host)))
    }

    /// Remount accepted state after a failed replacement. The new signal starts
    /// clear: merely restoring the surface must never create an exec retry loop.
    /// An explicit settings save can request another attempt; snapshots and
    /// prompt saves cannot. Pending values, prompts and uncertainty are retained.
    #[must_use]
    pub fn resume(host: Box<SettingsHost>) -> (Self, mpsc::Sender<SettingsRequest>) {
        let (send, inbox) = settings_channel();
        let (endpoint, unconfigured) = match bridge_endpoint::Runtime::configured(host.effective()) {
            Ok(endpoint) => (Some(endpoint), None),
            Err(reason) => (None, Some(reason)),
        };
        (
            Self {
                host,
                inbox,
                restart: Restart::default(),
                trace: None,
                account: None,
                endpoint,
                unconfigured,
            },
            send,
        )
    }

    #[must_use]
    pub fn without_restart(mut self) -> Self {
        self.host.disable_restart();
        self
    }

    pub fn permissions(&self) -> PortosPermissions {
        self.host.permissions()
    }

    /// The endpoint camera the agent's own snapshot uses; after `with_screen_camera`.
    pub fn own_camera(&self) -> Option<bridge_endpoint::OwnCamera> {
        self.endpoint.as_ref().and_then(|(runtime, _)| {
            let home = self.host.effective().home.as_ref()?;
            Some(
                runtime
                    .own_camera()
                    .with_media(crate::media::MediaFiles::new(&home.dir)),
            )
        })
    }

    pub fn muse_access(&self) -> crate::bridge_muse::Access {
        self.host.muse_access()
    }

    /// This generation's Muse link, for status, probe and unpair.
    #[must_use]
    pub fn with_muse(mut self, muse: Option<std::sync::Arc<crate::bridge_muse::Muse>>) -> Self {
        self.host.attach_muse(muse);
        self
    }

    #[must_use]
    pub fn with_trace(mut self, trace: crate::bridge_trace::Trace) -> Self {
        if self.host.take_voice_removed() {
            // No value: the removed voice is the account owner's choice.
            let _ = trace
                .clone()
                .record("settings.voice_removed", None, serde_json::json!({}));
        }
        self.trace = Some(trace);
        self
    }

    #[must_use]
    pub fn with_account(mut self, account: Account) -> Self {
        self.account = Some(account);
        self
    }

    /// Own this endpoint runtime, as a configured endpoint would.
    #[cfg(any(test, feature = "fake"))]
    #[must_use]
    pub fn with_endpoint(mut self, runtime: (bridge_endpoint::Runtime, bridge_endpoint::Control)) -> Self {
        self.endpoint = Some(runtime);
        self.unconfigured = None;
        self
    }

    /// Drive the bounded inbox only while this service generation is alive.
    /// The work future includes voice and all owned resource cleanup. Completion
    /// wins over queued requests, so no transaction can begin after it returns.
    /// The status callback is sampled at commit, never cached at bind time.
    pub async fn scope<T>(
        self,
        work: impl Future<Output = T>,
        link_status: impl Fn() -> LinkStatusV1,
    ) -> (T, SettingsCompletion) {
        self.scope_with_grant(work, link_status, || None).await
    }

    pub async fn scope_with_grant<T>(
        mut self,
        work: impl Future<Output = T>,
        link_status: impl Fn() -> LinkStatusV1,
        current_grant: impl Fn() -> Option<Arc<Grant>>,
    ) -> (T, SettingsCompletion) {
        let (runtime, control) = self.endpoint.take().unzip();
        if runtime.is_none()
            && let Some((reason, trace)) = self.unconfigured.zip(self.trace.as_mut())
            && self
                .host
                .effective()
                .portos_endpoint
                .enabled_when(bridge_endpoint::sign_in::linked(current_grant().as_deref()))
        {
            let _ = trace.record("endpoint.unconfigured", None, serde_json::json!({ "reason": reason }));
        }
        let trace = runtime.as_ref().and(self.trace.clone());
        // One boxed settings future for both owners keeps it off the stack.
        let settings = Box::pin(self.serve_inbox(work, link_status, &current_grant, control.as_ref()));
        match runtime {
            Some(runtime) => Box::pin(runtime.scope(settings, &current_grant, trace)).await,
            // With no endpoint a local voice owner still lets a screen action start a session.
            None => bridge_endpoint::voice::local_scope(settings).await,
        }
    }

    async fn serve_inbox<T>(
        self,
        work: impl Future<Output = T>,
        link_status: impl Fn() -> LinkStatusV1,
        current_grant: &impl Fn() -> Option<Arc<Grant>>,
        endpoint: Option<&bridge_endpoint::Control>,
    ) -> (T, SettingsCompletion) {
        let Self {
            mut host,
            mut inbox,
            restart,
            mut trace,
            account,
            ..
        } = self;
        let board = account
            .as_ref()
            .map(|account| account.connections().clone())
            .unwrap_or_default();
        let mut connections = PageConnections::open(host.effective(), board, trace.clone());
        let able = host.restart_allowed().then_some(&restart);
        let result = restart
            .scope(async {
                tokio::pin!(work);
                loop {
                    // Work may itself hold the grant lock during refresh, so it also runs beside each step.
                    let done = tokio::select! {
                        biased;
                        result = &mut work => return result,
                        step = connections.next() => {
                            beside(work.as_mut(), connections.follow(step, able)).await
                        }
                        Some(request) = inbox.recv() => if request.is_connections() {
                            beside(work.as_mut(), connections.answer(request)).await
                        } else {
                            let handle = async {
                                if request.is_muse_probe() {
                                    request.probe_muse(
                                        host.as_mut(), SettingsHost::prepare_muse_probe, SettingsHost::finish_muse_probe,
                                    ).await;
                                    return;
                                }
                                let grant = current_grant();
                                let view = GrantView::read(grant.as_deref(), request.reads_portos()).await;
                                let (voice, picked) = voice_pick(account.as_ref(), &request).await;
                                request.commit(|operation| {
                                    let operation = match account_operation(account.as_ref(), &host, operation, picked) {
                                        Ok(operation) => operation,
                                        Err(reply) => return *reply,
                                    };
                                    let current = current_grant();
                                    let view = view.for_owner(grant.as_ref(), current.as_ref());
                                    commit_with_endpoint(&mut host, &restart, (trace.as_mut(), voice), operation,
                                        (link_status(), view, current.as_deref()), endpoint)
                                }).await;
                            };
                            beside(work.as_mut(), handle).await
                        }
                    };
                    if let Some(result) = done {
                        return result;
                    }
                }
            })
            .await;
        // Dropping the inbox closes queued receipts. No detached mutation task
        // remains to outlive this generation, including on future cancellation.
        (
            result,
            SettingsCompletion {
                restart_requested: restart.pending(),
                host,
            },
        )
    }
}

/// Run one step of the settings owner; the work's end wins over it.
async fn beside<T>(work: Pin<&mut impl Future<Output = T>>, step: impl Future<Output = ()>) -> Option<T> {
    tokio::select! {
        biased;
        result = work => Some(result),
        () = step => None,
    }
}

/// Before commit, the account voice owner reads a snapshot's stale voice again
/// and writes an explicit pick (owner, 2026-12-04).
async fn voice_pick<'a>(
    account: Option<&'a Account>,
    request: &SettingsRequest,
) -> (Option<&'a AccountVoice>, Option<Result<(), &'static str>>) {
    let Some(account) = account else {
        return (None, None);
    };
    let picked = account_voice::prepare(account.voice(), account.voice_readable(), request).await;
    (Some(account.voice()), picked)
}

/// The account owner answers its own operations; a refused voice pick refuses the save.
fn account_operation(
    account: Option<&Account>,
    host: &SettingsHost,
    operation: SettingsOperation,
    picked: Option<Result<(), &'static str>>,
) -> Result<SettingsOperation, Box<SettingsReply>> {
    let operation = match (account, operation) {
        (Some(account), SettingsOperation::OpenAiSnapshot) => return Err(Box::new(account.snapshot(host.api_key()))),
        (Some(account), SettingsOperation::OpenAiOperation(request)) => return Err(Box::new(account.start(request))),
        (_, operation) => operation,
    };
    account_voice::admit(operation, picked)
}

fn commit_with_endpoint(
    host: &mut SettingsHost,
    restart: &Restart,
    (trace, voice): (Option<&mut crate::bridge_trace::Trace>, Option<&AccountVoice>),
    operation: SettingsOperation,
    grant: (LinkStatusV1, GrantView, Option<&Grant>),
    endpoint: Option<&bridge_endpoint::Control>,
) -> SettingsReply {
    let before = endpoint.map(|_| host.effective().portos_endpoint.clone());
    let unlink = matches!(
        &operation,
        SettingsOperation::PortosV2(PortosOperationV2::Unlink { .. })
    );
    let mut reply = commit(host, restart, trace, operation, grant);
    if let Some(voice) = voice {
        voice.project(&mut reply);
    }
    if let Some((control, before)) = endpoint.zip(before) {
        endpoint_commit(control, &before, &host.effective().portos_endpoint, unlink, &mut reply);
    }
    reply
}

fn endpoint_commit(
    control: &bridge_endpoint::Control,
    before: &echo_config::PortosEndpoint,
    accepted: &echo_config::PortosEndpoint,
    unlink: bool,
    reply: &mut SettingsReply,
) {
    if unlink && matches!(reply, SettingsReply::AccountStarted(_)) {
        control.unlink();
    } else if before != accepted {
        control.accept(accepted);
    }
    if let SettingsReply::SnapshotV2(snapshot) = reply {
        control.present(snapshot);
    }
}

// Record only committed success, with selectors fixed before consuming input.
fn commit(
    host: &mut SettingsHost,
    restart: &Restart,
    trace: Option<&mut crate::bridge_trace::Trace>,
    operation: SettingsOperation,
    grant: (LinkStatusV1, GrantView, Option<&Grant>),
) -> SettingsReply {
    let (link, view, owner) = grant;
    let activation = matches!(&operation, SettingsOperation::PackActivation(..));
    let pack_only = activation || matches!(&operation, SettingsOperation::PackSelection(..));
    let prompt = match &operation {
        SettingsOperation::Prompt(echo_screen_server::PromptKind::Voice, _) => Some("voice"),
        SettingsOperation::Prompt(echo_screen_server::PromptKind::Runner, _) => Some("runner"),
        _ => None,
    };
    let legacy_v2 = matches!(
        &operation,
        SettingsOperation::SaveV2(patch) if crate::bridge_settings::legacy_only(&patch.settings)
    );
    let legacy_v1 = legacy_v1_cap_only(&operation);
    let mut reply = host.transaction_with_grant(operation, link, view.status, owner);
    if legacy_v2 {
        return reply;
    }
    if let (SettingsReply::SnapshotV2(snapshot), Some((state, challenge))) = (&mut reply, view.operation) {
        snapshot.portos.operation_state = state;
        snapshot.portos.challenge = challenge;
    }
    let (restart_pending, v2) = match &reply {
        SettingsReply::Saved(saved) | SettingsReply::PackSaved(saved, _, _) => (saved.restart_pending, false),
        SettingsReply::SavedV2(saved) => (saved.restart_pending, true),
        _ => return reply,
    };
    let pending = !pack_only && !legacy_v1 && prompt.is_none() && restart_pending && !restart.pending();
    let recorded = trace.map_or(Ok(()), |trace| {
        let (event, fields) = prompt.map_or_else(
            || ("settings.saved", serde_json::json!({"restart_pending":restart_pending})),
            |prompt| ("prompt.saved", serde_json::json!({"prompt":prompt})),
        );
        trace.record(event, None, fields)?;
        if pending {
            trace.record("settings.reexec_pending", None, serde_json::json!({}))?;
        }
        Ok::<(), crate::Error>(())
    });
    // Persistence has committed even if diagnostics fail. Keep ownership of the
    // pending restart, and refuse to claim a fully successful receipt.
    if pending {
        restart.request();
    }
    let error = || "settings: trace unavailable after commit".into();
    match (recorded, activation, v2) {
        (Ok(()), _, _) => reply,
        (Err(_), true, _) => SettingsReply::PackActivationUncertain,
        (Err(_), false, true) => SettingsReply::PersistenceV2(SettingsErrorV2 {
            version: SettingsVersionV2,
            message: error(),
        }),
        (Err(_), false, false) => SettingsReply::Persistence(SettingsErrorV1 {
            version: SettingsVersionV1,
            message: error(),
        }),
    }
}

fn legacy_v1_cap_only(operation: &SettingsOperation) -> bool {
    matches!(
        operation,
        SettingsOperation::Save(patch)
            if patch.settings.voice.is_none() && patch.settings.codex.is_none()
                && patch.settings.agent.as_ref().is_some_and(|agent| {
                    agent.daily_request_cap.is_none() && agent.max_tool_calls.is_some()
                })
    )
}

#[cfg(test)]
#[path = "settings_service_tests.rs"]
mod tests;
