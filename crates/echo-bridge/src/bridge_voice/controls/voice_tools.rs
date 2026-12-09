//! One process-owned MCP/policy/ledger lifetime spans every voice call.
use super::tool_policy::Policy;
use crate::{
    Error,
    bridge_a2ui::A2ui,
    bridge_codex::ToolBudget,
    bridge_mcp::{self, Token},
    bridge_notes::{Local, NAMES, Notes},
    bridge_runtime::bridge_screen::Screen,
    bridge_settings::portos_permissions::PortosPermissions,
    bridge_trace::{PortosReceipts, Trace},
};
use echo_agent_api::{ToolError, ToolHost, ToolResult, ToolSpec};
use echo_config::BridgeConfig;
use echo_delegation::codex_dispatch::Catalog;
use echo_mcp_client::{McpClient, McpError};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
#[path = "voice_tools/connections.rs"]
mod connections;
#[path = "voice_tools/emotion.rs"]
pub(super) mod emotion;
#[cfg(test)]
pub(crate) use emotion::Art;
pub(crate) use emotion::Faces;
#[path = "voice_tools/muse.rs"]
mod muse;
#[path = "voice_tools/runner_skills.rs"]
mod runner_skills;
#[path = "voice_tools/session_host.rs"]
mod session_host;
use runner_skills::READ_SKILL;
pub use runner_skills::RunnerSkills;
pub(crate) use runner_skills::normalize_skill_arguments;
pub(super) use session_host::{Session, session_specs};

/// Bounds Port OS catalog discovery well inside the call's connect deadline.
const DISCOVERY: Duration = Duration::from_secs(5);
const MCP_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

pub(super) struct Mcp {
    client: Option<McpClient<Token>>,
    trace: Trace,
    receipts: Option<PortosReceipts>,
    grant: Option<Arc<bridge_mcp::Grant>>,
    portos_permissions: Option<PortosPermissions>,
    own_camera: Option<crate::bridge_endpoint::OwnCamera>,
}

impl Mcp {
    fn new(
        client: Option<McpClient<Token>>,
        trace: Trace,
        server: Option<&echo_config::McpServer>,
        grant: Option<Arc<bridge_mcp::Grant>>,
        portos_permissions: Option<PortosPermissions>,
    ) -> Self {
        let receipts = server
            .filter(|server| server.auth == echo_config::McpAuth::PortosDeviceCode)
            .map(|server| PortosReceipts::new(trace.clone(), server.name.clone()));
        Self {
            client,
            trace,
            receipts,
            grant,
            portos_permissions,
            own_camera: None,
        }
    }

    async fn call(&self, client: &McpClient<Token>, name: &str, args: Value) -> Result<ToolResult, ToolError> {
        let Some(grant) = &self.grant else {
            return client.call(name, args).await.map_err(Into::into);
        };
        if let Some(permissions) = &self.portos_permissions
            && permissions.managed()
        {
            let scopes = grant.granted_scopes().await;
            if !permissions.permits(name, scopes.as_deref()) {
                return Err(ToolError::Denied);
            }
        }
        // A linked, permitted snapshot of this Echo is served by its own camera.
        if let Some(own) = &self.own_camera
            && grant.link_status() == echo_screen_contract::settings_v1::LinkStatusV1::Linked
            && let Some((target, payload)) = own.admits(name, &args)
        {
            return Ok(own.serve(target, payload, Some(&self.trace)).await);
        }
        let generation = grant.scope_generation();
        match client.call(name, args).await {
            Err(McpError::InsufficientScope { scope }) => {
                grant
                    .scope_denied(generation, name, scope)
                    .map_err(|_| ToolError::Transport)?;
                Ok(ToolResult {
                    content: json!([{"type":"text","text": format!(
                        "mcp.scope_insufficient: {name} requires {scope}. Link Echo to Port OS again to control devices."
                    )}]),
                    is_error: true,
                })
            }
            result => result.map_err(Into::into),
        }
    }
}

impl ToolHost for Mcp {
    async fn list_tools(&self) -> Result<Vec<ToolSpec>, ToolError> {
        match &self.client {
            Some(host) => {
                let tools = host.list_tools().await?;
                if let Some(receipts) = &self.receipts {
                    receipts.catalog(tools.len()).map_err(|_| ToolError::Transport)?;
                }
                Ok(tools)
            }
            None => Ok(vec![]),
        }
    }
    async fn call_tool(&self, name: &str, args: Value, key: &str) -> Result<ToolResult, ToolError> {
        let client = self.client.as_ref().ok_or(ToolError::Denied)?;
        let ordinal = if let Some(receipts) = &self.receipts {
            receipts.attempt(name, key).map_err(|_| ToolError::Transport)?
        } else {
            self.trace
                .clone()
                .tool_attempt(name, key)
                .map_err(|_| ToolError::Transport)?;
            0
        };
        let result = self.call(client, name, args).await;
        if let Some(receipts) = &self.receipts {
            receipts
                .complete(name, ordinal, result.as_ref().is_ok_and(|result| !result.is_error))
                .map_err(|_| ToolError::Transport)?;
        }
        result
    }
}

pub(super) struct Tools {
    pub host: Option<Local<Policy<Mcp>>>,
    pub budget: ToolBudget,
    pub(super) skills: RunnerSkills,
    muse: Option<Arc<crate::bridge_muse::Muse>>,
    muse_access: Option<crate::bridge_muse::Access>,
    allowed: Vec<String>,
    server: Option<String>,
    specs: Option<Vec<ToolSpec>>,
    runtime: Option<bridge_mcp::Runtime>,
    shared_grant: Option<Arc<bridge_mcp::Grant>>,
    portos_permissions: Option<PortosPermissions>,
    own_camera: Option<crate::bridge_endpoint::OwnCamera>,
    trace: Option<Trace>,
    a2ui: Option<A2ui>,
    faces: Option<emotion::Faces>,
    /// The connection tools' per-call owner; none without a home.
    connections: Option<Box<connections::Offer>>,
    cloud: Option<crate::bridge_cloud::Cloud>,
    /// A page that draws A2UI was attached when this call started.
    screen_offered: bool,
}

impl Tools {
    pub fn new(config: &BridgeConfig, utc_day: Arc<dyn Fn() -> u64 + Send + Sync>) -> Self {
        Self {
            host: None,
            budget: ToolBudget::new(config.agent.daily_request_cap, move || Ok(utc_day())),
            skills: RunnerSkills::default(),
            muse: None,
            muse_access: None,
            allowed: config
                .mcp
                .server
                .first()
                .map_or_else(Vec::new, |server| server.allow_tools.clone()),
            specs: None,
            server: config.mcp.server.first().map(|server| server.name.clone()),
            runtime: None,
            shared_grant: None,
            portos_permissions: None,
            own_camera: None,
            trace: None,
            a2ui: None,
            faces: None,
            connections: None,
            cloud: None,
            screen_offered: false,
        }
    }

    pub(super) fn with_own_camera(mut self, camera: Option<crate::bridge_endpoint::OwnCamera>) -> Self {
        self.own_camera = camera;
        self
    }

    /// The call-local guidance for the bridge's own capabilities: owner skills,
    /// faces, Muse, the screen, and this device's own Port OS endpoint and camera while paired.
    pub(in crate::bridge_voice) fn append_guidance(&self, runner: &mut String, voice: &mut String) {
        self.skills.append_instructions(runner);
        self.skills.append_voice(voice);
        self.append_faces(runner, voice);
        crate::bridge_cloud::append_guidance(self.cloud.as_ref(), runner, voice);
        if self.muse_enabled() {
            voice.push_str("\n\nHand off an explicit request to use Muse and wait for its result.");
            runner.push_str("\n\nWhen the user asks to use Muse, call ask_muse with the request itself. Leave transcripts, credentials, and unrelated context out of the request. Relay the tool's outcome honestly.");
        }
        let own = self
            .own_camera
            .as_ref()
            .and_then(crate::bridge_endpoint::OwnCamera::guidance);
        if let Some((own_runner, own_voice)) = own {
            runner.push_str("\n\n");
            runner.push_str(&own_runner);
            voice.push_str("\n\n");
            voice.push_str(&own_voice);
        }
    }

    pub(super) fn with_portos_permissions(mut self, permissions: Option<PortosPermissions>) -> Self {
        self.portos_permissions = permissions;
        self
    }

    pub(super) fn with_runner_skills(mut self, skills: Option<&RunnerSkills>) -> Self {
        self.skills = skills.cloned().unwrap_or_default();
        self
    }

    pub async fn open(
        &mut self,
        config: &BridgeConfig,
        screen: &Screen,
        trace: &mut Trace,
        epoch: Option<u64>,
    ) -> Result<(), Error> {
        if self.shared_grant.is_none() {
            self.runtime = open_portos(config, screen, trace, epoch, None).await?;
        }
        let client = config
            .mcp
            .server
            .first()
            .map(|server| {
                let ca_pem = if server.auth == echo_config::McpAuth::PortosDeviceCode {
                    bridge_mcp::Settings::ca_pem(config)?
                } else {
                    None
                };
                McpClient::with_ca(
                    server.clone(),
                    Token::new(server.clone(), self.grant()),
                    MCP_REQUEST_TIMEOUT,
                    ca_pem.as_deref(),
                )
                .map_err(|_| Error::Input)
            })
            .transpose()?;
        let mut mcp = Mcp::new(
            client,
            trace.clone(),
            config.mcp.server.first(),
            self.grant(),
            self.portos_permissions.clone(),
        );
        mcp.own_camera.clone_from(&self.own_camera);
        let host = Policy::new(
            mcp,
            &self.allowed,
            &config.audit.log_dir,
            screen.approvals.clone(),
            screen.presentation.clone(),
        )
        .map_err(|_| Error::Unavailable)?;
        self.host = Some(Local {
            host,
            notes: Notes::new(config.home.as_ref(), trace.clone()),
        });
        self.trace = Some(trace.clone());
        self.a2ui = screen.a2ui();
        self.faces = emotion::Faces::offered(screen, trace).map(|faces| faces.voiced(config.live.protocol));
        self.connections = connections::Offer::open(config, screen, trace);
        self.cloud = crate::bridge_cloud::Cloud::offered(config, trace, self.cloud.take());
        if let (Some(a2ui), Some(voice)) = (&self.a2ui, crate::bridge_endpoint::voice::Voice::current()) {
            a2ui.attach_voice(voice);
        }
        Ok(())
    }

    /// Offer this call the screen tools and the built-in echo-screen skill only while a page that draws A2UI is
    /// attached; a headless screen cannot honour them (4.4). Once per call, before its instructions and catalog.
    pub(in crate::bridge_voice) async fn offer_screen(&mut self) {
        self.screen_offered = match &self.a2ui {
            Some(a2ui) => a2ui.attached().await,
            None => false,
        };
        let offered = self.a2ui.as_ref().filter(|_| self.screen_offered);
        if let Some(a2ui) = offered {
            a2ui.offered();
        }
        let skill = match offered {
            Some(a2ui) => Some(a2ui.call_skill().await),
            None => None,
        };
        self.skills.with_screen(skill);
    }

    pub fn grant(&self) -> Option<Arc<bridge_mcp::Grant>> {
        self.shared_grant
            .clone()
            .or_else(|| self.runtime.as_ref().map(|runtime| runtime.grant.clone()))
    }

    pub(super) fn share_grant(&mut self, grant: Arc<bridge_mcp::Grant>) {
        self.shared_grant = Some(grant);
    }

    pub async fn catalog(&mut self) -> Result<Catalog, Error> {
        if self.specs.is_none() {
            let host = self.host.as_ref().ok_or(Error::Unavailable)?;
            self.specs = match self.grant() {
                Some(grant) => self.discover_portos(host, &grant).await?,
                None => Some(host.list_tools().await.map_err(|_| Error::Unavailable)?),
            };
        }
        // Link can complete through the operator endpoint before the first wake.
        // Discovery occurs once, before thread/start, and never grants authority.
        let mut local = session_specs().to_vec();
        if let Some(a2ui) = self.a2ui.as_ref().filter(|_| self.screen_offered) {
            local.extend(a2ui.specs());
        }
        local.extend(self.faces.iter().flat_map(|_| emotion::Faces::specs()));
        local.extend(self.host.as_ref().ok_or(Error::Unavailable)?.notes.specs());
        local.extend(self.skills.spec());
        local.extend(self.muse_enabled().then(crate::bridge_muse::tool_spec));
        local.extend(
            self.connections
                .iter()
                .flat_map(|_| crate::bridge_connections::tools::specs()),
        );
        local.extend(self.cloud.iter().flat_map(|_| crate::bridge_cloud::specs()));
        local_catalog(self.specs.clone().unwrap_or_default(), &self.allowed, local)
    }

    /// An unlinked, revoked or unreachable Port OS never stops voice: this call
    /// advertises no server tools and the next call discovers again. No token
    /// is requested without a usable grant, so nothing is rejected on screen.
    /// Only the safe category is traced; no remote text or token.
    async fn discover_portos(
        &self,
        host: &Local<Policy<Mcp>>,
        grant: &bridge_mcp::Grant,
    ) -> Result<Option<Vec<ToolSpec>>, Error> {
        let reason = if grant.link_status() == echo_screen_contract::settings_v1::LinkStatusV1::Linked {
            match tokio::time::timeout(DISCOVERY, host.list_tools()).await {
                Ok(Ok(specs)) => return Ok(Some(specs)),
                Ok(Err(ToolError::Unauthorized)) => "unauthorized",
                Ok(Err(ToolError::Timeout)) | Err(_) => "timeout",
                Ok(Err(_)) => "unavailable",
            }
        } else {
            "unlinked"
        };
        self.trace.clone().ok_or(Error::Unavailable)?.record(
            "mcp.tools_list.unavailable",
            None,
            json!({"server":self.server,"reason":reason}),
        )?;
        Ok(None)
    }

    pub async fn close(&mut self) {
        self.host = None;
        if let Some(runtime) = &mut self.runtime {
            runtime.close().await;
        }
    }
}

pub(super) async fn open_portos(
    config: &BridgeConfig,
    screen: &Screen,
    trace: &mut Trace,
    epoch: Option<u64>,
    account: Option<crate::bridge_settings::openai_account::Account>,
) -> Result<Option<bridge_mcp::Runtime>, Error> {
    let Some(settings) = bridge_mcp::Settings::configured(config)? else {
        return Ok(None);
    };
    let mut runtime =
        bridge_mcp::Runtime::open_with_account(settings, screen.presentation.clone(), trace.clone(), epoch, account)
            .await?;
    if let Err(error) = trace.record(
        "mcp.operator.listening",
        None,
        json!({"address":runtime.address.to_string()}),
    ) {
        runtime.close().await;
        return Err(error);
    }
    Ok(Some(runtime))
}

/// Append both builtins after discovery. A discovered tool may neither
/// duplicate nor displace either builtin's exact alias.
pub(super) fn session_catalog(specs: Vec<ToolSpec>, allowed: &[String]) -> Result<Catalog, Error> {
    local_catalog(specs, allowed, session_specs().to_vec())
}

fn local_catalog(specs: Vec<ToolSpec>, allowed: &[String], local: Vec<ToolSpec>) -> Result<Catalog, Error> {
    let mut reserved = NAMES.to_vec();
    reserved.extend(crate::bridge_a2ui::NAMES);
    reserved.extend([crate::bridge_muse::TOOL].into_iter().chain(emotion::TOOLS));
    reserved.extend(crate::bridge_connections::tools::NAMES);
    reserved.extend(crate::bridge_cloud::NAMES);
    if local.iter().any(|spec| spec.name == READ_SKILL) {
        reserved.push(READ_SKILL);
    }
    Catalog::with_local(specs, allowed, local, &reserved).map_err(|_| Error::Input)
}

pub(super) async fn conversation<L, R, W, P>(
    mut device: (&L, &mut L::Events, <L::Events as echo_link::LinkEvents>::Run),
    io: &mut echo_codex::codex_io::RpcIo<R, W>,
    peer: P,
    options: (super::ConversationOptions<'_>, &mut Tools, tokio::time::Instant),
    cancelled: impl std::future::Future<Output = ()>,
    mut observe: impl FnMut(super::SessionNotice) -> Result<(), Error>,
) -> Result<u64, Error>
where
    L: echo_link::EchoLink,
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
    P: echo_media::MediaPeer,
{
    let (options, tools, opened) = options;
    let mut call = crate::bridge_codex::MediaCall::new(io, peer).with_client_tools(tools.client_tools());
    crate::bridge_vision::prepare(tools.own_camera.as_ref(), &mut call);
    tokio::pin!(cancelled);
    let work = async {
        // Discovery can outlast the chime. Keep its receipt, ordered mute and
        // microphone capture supervised through both discovery and call start.
        let (catalog, run) = super::earcon::negotiating(
            device.1,
            super::earcon::capture_during(&mut device.2, async {
                let catalog = tokio::select! {
                    biased;
                    () = cancelled.as_mut() => return Err(Error::Control),
                    () = crate::bridge_endpoint::voice::ending() => return Err(Error::Control),
                    result = tokio::time::timeout_at(options.deadline, tools.catalog()) => result.map_err(|_| Error::Deadline)??,
                };
                let trace = tools.trace.as_ref().ok_or(Error::Unavailable)?.clone();
                call.trace_setup(trace.clone())?;
                call.trace_tools(trace, &catalog, tools.server.as_deref(), tools.a2ui.as_ref().map(A2ui::seen));
                let run = tokio::select! {
                    biased;
                    () = cancelled.as_mut() => return Err(Error::Control),
                    () = crate::bridge_endpoint::voice::ending() => return Err(Error::Control),
                    result = crate::bridge_world::open_call(
                        opened, options.session.listen_timeout, options.session.session_max, options.session.response_timeout,
                        crate::bridge_endpoint::remote_start::open(&mut call, &options.call, catalog.tools().to_vec(), options.deadline),
                    ) => result?,
                };
                Ok((catalog, run))
            }),
            &mut observe,
        )
        .await?;
        observe(super::SessionNotice::Connected)?;
        let _vision = crate::bridge_vision::start(tools.own_camera.as_ref(), &mut call, tools.trace.clone()).await;
        let (session, wiring) = tools.session_parts()?;
        // Keep the retained scheduler/run future off the Windows main stack.
        Box::pin(super::voice_session::session_conversation(
            device,
            &mut call,
            (session, catalog, tools.budget.clone()),
            Some(wiring),
            (options.session, opened, Some(run)),
            cancelled.as_mut(),
            &mut observe,
        ))
        .await
    };
    // The camera view follows the user's speech within this call only.
    let result = crate::bridge_vision::speech_scope(work).await;
    let cleanup =
        crate::bridge_world::close_call(call.close(tokio::time::Instant::now() + Duration::from_secs(2))).await;
    super::voice_session::settled(result, cleanup)
}

#[cfg(test)]
#[path = "voice_tools/connections_tests.rs"]
mod connections_tests;
#[cfg(test)]
#[path = "voice_tools/mcp_trust_tests.rs"]
mod mcp_trust_tests;
#[cfg(test)]
#[path = "voice_tools/muse_tests.rs"]
mod muse_tests;
