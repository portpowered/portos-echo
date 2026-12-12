//! A tool host the tests read back, and the tool exchange the fake app server plays.
use super::{Checked, Server, notification, write};
use crate::bridge_codex::ToolBudget;
use echo_agent_api::{ToolError, ToolHost, ToolResult, ToolSpec};
use echo_delegation::codex_dispatch::Catalog;
use serde_json::{Value, json};
use std::{
    future::Future,
    sync::{Arc, Mutex},
};
use tokio::sync::Notify;

/// A tool host that answers each call with its arguments, or stalls, or fails.
pub struct Host {
    pub state: Arc<HostState>,
    pub stalled: bool,
    pub error: bool,
}

/// The calls a [`Host`] received, as name, arguments and key; `entered` wakes on each.
#[derive(Default)]
pub struct HostState {
    pub calls: Mutex<Vec<(String, Value, String)>>,
    pub entered: Notify,
}

impl ToolHost for Host {
    fn list_tools(&self) -> impl Future<Output = Result<Vec<ToolSpec>, ToolError>> {
        std::future::ready(Ok(vec![]))
    }
    async fn call_tool(&self, name: &str, args: Value, key: &str) -> Result<ToolResult, ToolError> {
        self.state
            .calls
            .lock()
            .map_err(|_| ToolError::Server("poisoned calls".into()))?
            .push((name.into(), args.clone(), key.into()));
        self.state.entered.notify_one();
        if self.stalled || args["text"] == "stall" {
            std::future::pending::<()>().await;
        }
        if self.error {
            return Err(ToolError::Server("untrusted body".into()));
        }
        Ok(ToolResult {
            content: args,
            is_error: false,
        })
    }
}

/// The catalog of the server's allowed `test.echo` tool.
///
/// # Errors
/// As [`catalog_with_local`].
pub fn catalog() -> Checked<Catalog> {
    catalog_with_local(Vec::new())
}

/// The catalog of the server's allowed `test.echo` tool and the `local` tools.
///
/// # Errors
/// The catalog refused the tools.
pub fn catalog_with_local(local: Vec<ToolSpec>) -> Checked<Catalog> {
    Catalog::with_local(
        vec![ToolSpec {
            name: "test.echo".into(),
            description: "Echo text".into(),
            input_schema: json!({"type":"object"}),
        }],
        &["test.echo".into()],
        local,
        &[crate::bridge_muse::TOOL],
    )
    .map_err(|error| format!("{error:?}"))
}

/// A budget of 100 tool turns on UTC day 10.
#[must_use]
pub fn budget() -> ToolBudget {
    ToolBudget::new(100, || Ok(10))
}

/// Send a `method` turn notification for turn `id` on `thread-1`.
///
/// # Errors
/// The pipe failed.
pub async fn turn(server: &mut Server, method: &str, id: &str) -> Checked<()> {
    notification(server, method, json!({"threadId":"thread-1","turn":{"id":id}})).await
}

/// Ask the call for `test_echo` as request `request` in `turn`.
///
/// # Errors
/// The pipe failed.
pub async fn tool(server: &mut Server, request: Value, turn: &str, call: &str) -> Checked<()> {
    write(
        server,
        json!({"id":request,"method":"item/tool/call","params":{
            "threadId":"thread-1","turnId":turn,"callId":call,"tool":"test_echo","arguments":{"text":"echo"}
        }}),
    )
    .await
}

/// Send the assistant's `done` transcript.
///
/// # Errors
/// The pipe failed.
pub async fn done(server: &mut Server) -> Checked<()> {
    notification(
        server,
        "thread/realtime/transcript/done",
        json!({"threadId":"thread-1","role":"assistant","text":"done"}),
    )
    .await
}
