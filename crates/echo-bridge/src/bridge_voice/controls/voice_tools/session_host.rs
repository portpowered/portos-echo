//! The runner's bridge-owned tools: session control, the skill reader, faces
//! and the screen (design 2026-12-02-a2ui-screen.md 4.4). Every other name
//! keeps the MCP policy host.
use super::super::session_tools::{END, EXTEND};
use super::RunnerSkills;
use super::emotion::{Faces, TOOL};
use super::runner_skills::READ_SKILL;
use crate::bridge_a2ui::A2ui;
use crate::bridge_codex::{SessionCommand, SessionRequest};
use echo_agent_api::{ToolError, ToolHost, ToolResult, ToolSpec};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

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
        }
    }
}

impl<H: ToolHost + Sync> ToolHost for Session<H> {
    async fn list_tools(&self) -> Result<Vec<ToolSpec>, ToolError> {
        self.host.list_tools().await
    }
    async fn call_tool(&self, name: &str, args: Value, key: &str) -> Result<ToolResult, ToolError> {
        if let Some(a2ui) = &self.a2ui
            // Boxed: the screen tools stay off the stack of every other tool call.
            && let Some(result) = Box::pin(a2ui.call_tool(name, &args)).await
        {
            return Ok(result);
        }
        if name == TOOL
            && let Some(faces) = &self.faces
        {
            return Ok(faces.call(&args).await);
        }
        // Raw arguments never leave this host; only the parsed command does.
        let command = match name {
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
