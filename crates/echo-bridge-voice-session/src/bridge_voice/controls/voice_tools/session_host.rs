//! The runner's bridge-owned tools: session control, the skill reader, faces
//! and the screen (design 2026-12-02-a2ui-screen.md 4.4). Every other name
//! keeps the MCP policy host.
use super::super::session_tools::{END, EXTEND};
use super::RunnerSkills;
use super::emotion::Faces;
use super::runner_skills::READ_SKILL;
use crate::bridge_a2ui::A2ui;
use crate::bridge_cloud::Cloud;
use crate::bridge_codex::{SessionCommand, SessionRequest};
use crate::bridge_connections::{ConnectionRequest, ConnectionTool};
use crate::bridge_wake::{cron, upload};
use echo_agent_api::{ToolError, ToolHost, ToolResult, ToolSpec};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

/// Discovered tools cannot impersonate a bridge-owned alias.
pub(super) fn local_catalog(
    specs: Vec<ToolSpec>,
    allowed: &[String],
    local: Vec<ToolSpec>,
) -> Result<super::Catalog, crate::Error> {
    let mut reserved = crate::bridge_notes::NAMES.to_vec();
    reserved.extend(crate::bridge_a2ui::NAMES);
    reserved.extend([crate::bridge_muse::TOOL].into_iter().chain(super::emotion::TOOLS));
    reserved.extend(crate::bridge_connections::tools::NAMES);
    reserved.extend(crate::bridge_cloud::NAMES);
    reserved.extend(super::audio::NAMES);
    reserved.extend(cron::NAMES);
    if local.iter().any(|spec| spec.name == READ_SKILL) {
        reserved.push(READ_SKILL);
    }
    super::Catalog::with_local(specs, allowed, local, &reserved).map_err(|_| crate::Error::Input)
}

impl super::Tools {
    /// # Errors
    /// The tools are not open, or Port OS's catalog does not form one.
    pub async fn catalog(&mut self) -> Result<super::Catalog, crate::Error> {
        if self.specs.is_none() {
            let host = self.host.as_ref().ok_or(crate::Error::Unavailable)?;
            self.specs = match self.grant() {
                Some(grant) => self.discover_portos(host, &grant).await?,
                None => Some(host.list_tools().await.map_err(|_| crate::Error::Unavailable)?),
            };
        }
        // Link can complete through the operator endpoint before the first wake.
        // Discovery occurs once, before thread/start, and never grants authority.
        let mut local = session_specs().to_vec();
        if let Some(a2ui) = self.a2ui.as_ref().filter(|_| self.screen_offered) {
            local.extend(a2ui.specs());
        }
        local.extend(self.faces.iter().flat_map(|_| Faces::specs()));
        local.extend(super::audio::specs());
        local.push(upload::spec());
        local.extend(self.host.as_ref().ok_or(crate::Error::Unavailable)?.notes.specs());
        local.extend(self.skills.spec());
        local.extend(self.muse_enabled().then(crate::bridge_muse::tool_spec));
        local.extend(
            self.connections
                .iter()
                .flat_map(|_| crate::bridge_connections::tools::specs()),
        );
        local.extend(self.cloud.iter().flat_map(|_| crate::bridge_cloud::specs()));
        local.extend(self.timers.iter().flat_map(|_| cron::runner_specs()));
        local_catalog(self.specs.clone().unwrap_or_default(), &self.allowed, local)
    }
}

/// Bridge-owned session tools, advertised after the discovered MCP tools.
pub(in crate::bridge_voice) fn session_specs() -> [ToolSpec; 2] {
    [
        ToolSpec {
            name: EXTEND.into(),
            description: "Extend listening for this voice session within its configured bound.".into(),
            input_schema: json!({"type":"object","properties":{"seconds":{"type":"integer","minimum":1}},
                "required":["seconds"],"additionalProperties":false}),
        },
        ToolSpec {
            name: END.into(),
            description: "End this voice session now, stopping any reply and work still in progress.".into(),
            input_schema: json!({"type":"object","properties":{},"additionalProperties":false}),
        },
    ]
}

/// Routes session builtins to the run owner as validated commands; every
/// other name keeps the MCP policy host's consent, ledger and authorization.
#[derive(Clone)]
pub(in crate::bridge_voice) struct Session<H> {
    host: H,
    skills: RunnerSkills,
    requests: mpsc::Sender<SessionRequest>,
    run: tokio::sync::watch::Receiver<Option<Arc<()>>>,
    /// The screen's tools; none without a screen.
    a2ui: Option<A2ui>,
    /// `show_emotion`; none without a served screen.
    faces: Option<Faces>,
    /// The call's connections owner; none without a home.
    connections: Option<mpsc::Sender<ConnectionRequest>>,
    /// The Codex Cloud tools; none outside `ChatGPT` mode.
    cloud: Option<Cloud>,
    audio: Option<super::audio::Audio>,
    timers: Option<cron::Timers>,
    upload: Option<upload::Upload>,
}

impl<H> Session<H> {
    pub(in crate::bridge_voice) fn new(
        host: H,
        skills: RunnerSkills,
        requests: mpsc::Sender<SessionRequest>,
        run: tokio::sync::watch::Receiver<Option<Arc<()>>>,
        (a2ui, faces): (Option<A2ui>, Option<Faces>),
    ) -> Self {
        Self {
            host,
            skills,
            requests,
            run,
            a2ui,
            faces,
            connections: None,
            cloud: None,
            audio: None,
            timers: None,
            upload: None,
        }
    }

    #[must_use]
    pub(in crate::bridge_voice) fn with_connections(mut self, connections: mpsc::Sender<ConnectionRequest>) -> Self {
        self.connections = Some(connections);
        self
    }

    #[must_use]
    pub(in crate::bridge_voice) fn with_cloud(mut self, cloud: Option<Cloud>) -> Self {
        self.cloud = cloud;
        self
    }

    #[must_use]
    pub(in crate::bridge_voice) fn with_audio(mut self, audio: super::audio::Audio) -> Self {
        self.audio = Some(audio);
        self
    }

    #[must_use]
    pub(super) fn with_timers(mut self, timers: Option<cron::Timers>) -> Self {
        self.timers = timers;
        self
    }

    #[must_use]
    pub(in crate::bridge_voice) fn with_upload(mut self, upload: Option<upload::Upload>) -> Self {
        self.upload = upload;
        self
    }
}

impl<H: ToolHost + Sync> ToolHost for Session<H> {
    async fn list_tools(&self) -> Result<Vec<ToolSpec>, ToolError> {
        self.host.list_tools().await
    }
    async fn call_tool(&self, name: &str, args: Value, key: &str) -> Result<ToolResult, ToolError> {
        if let Some(timers) = &self.timers {
            let run = self.run.borrow().clone();
            if let Some(result) = Box::pin(timers.runner_tool(name, &args, run.as_ref())).await {
                return result;
            }
        }
        if super::audio::NAMES.contains(&name)
            && let Some(audio) = &self.audio
            && let Some(result) = Box::pin(audio.call(name, &args)).await
        {
            return Ok(result);
        }
        if let Some(a2ui) = &self.a2ui
            // Boxed: the screen tools stay off the stack of every other tool call.
            && let Some(result) = Box::pin(a2ui.call_tool(name, &args)).await
        {
            return Ok(result);
        }
        if let Some(faces) = &self.faces
            && let Some(result) = faces.call_tool(name, &args).await
        {
            return Ok(result);
        }
        if let (Some(connections), Some(tool)) = (&self.connections, ConnectionTool::named(name)) {
            let (reply, answer) = oneshot::channel();
            let request = ConnectionRequest { tool, args, reply };
            connections.send(request).await.map_err(|_| ToolError::Transport)?;
            return answer.await.map_err(|_| ToolError::Transport);
        }
        if let Some(cloud) = &self.cloud {
            let run = self.run.borrow().clone();
            if let Some(result) = Box::pin(cloud.call(name, &args, run.as_ref())).await {
                return Ok(result);
            }
        }
        // Raw arguments never leave this host; only the parsed command does.
        let command = match name {
            upload::NAME => return Box::pin(self.upload.as_ref().ok_or(ToolError::Denied)?.call(&args)).await,
            READ_SKILL if self.skills.is_enabled() => return Ok(self.skills.read(&args)),
            EXTEND => match args.as_object().map(|object| (object.len(), object.get("seconds"))) {
                Some((1, Some(seconds))) => seconds
                    .as_u64()
                    .filter(|seconds| *seconds > 0)
                    .map_or(SessionCommand::Invalid { end: false }, SessionCommand::Extend),
                _ => SessionCommand::Invalid { end: false },
            },
            END if args.as_object().is_some_and(serde_json::Map::is_empty) => SessionCommand::End,
            END => SessionCommand::Invalid { end: true },
            _ => return self.host.call_tool(name, args, key).await,
        };
        let (reply, answer) = oneshot::channel();
        let request = SessionRequest {
            command,
            key: key.into(),
            run: self.run.borrow().clone(),
            reply,
        };
        self.requests.send(request).await.map_err(|_| ToolError::Transport)?;
        answer.await.map_err(|_| ToolError::Transport)
    }
}
