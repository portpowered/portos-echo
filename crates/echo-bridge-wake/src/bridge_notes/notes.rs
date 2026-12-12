//! The agent home's prompt tools and its descriptor-relative file helpers. Every
//! filesystem operation is relative to an opened directory, never to a
//! previously checked pathname. No payload diagnostics.
//!
//! The notes tools retired (B6): Codex's own file tools edit the household
//! notes in `home/workspace/notes`, copied there from `home/notes`, which stays.
pub use echo_bridge_host::notes_files;
mod notes_prompts;
#[cfg(test)]
mod notes_walk_tests;

use crate::bridge_trace::Trace;
use echo_agent_api::{ToolError, ToolHost, ToolResult, ToolSpec};
use serde_json::{Value, json};
use std::path::PathBuf;

pub const NAMES: [&str; 2] = ["prompt_read", "prompt_write"];

#[derive(Clone)]
pub struct Notes {
    prompt_home: Option<PathBuf>,
    trace: Trace,
}

impl Notes {
    /// `agent_tools.notes` no longer selects anything (B6).
    #[must_use]
    pub fn new(home: Option<&echo_config::HomeConfig>, trace: Trace) -> Self {
        Self {
            prompt_home: home
                .filter(|home| home.agent_tools.prompts)
                .map(|home| home.dir.clone()),
            trace,
        }
    }

    #[must_use]
    pub fn specs(&self) -> Vec<ToolSpec> {
        if self.prompt_home.is_some() {
            notes_prompts::specs()
        } else {
            vec![]
        }
    }

    /// # Errors
    /// The tool name is not a prompt tool, or its attempt cannot be traced.
    pub fn call(&self, name: &str, args: &Value, key: &str) -> Result<ToolResult, ToolError> {
        // Only authored tool names enter receipts, including forged disabled calls.
        if !NAMES.contains(&name) {
            return Err(ToolError::Denied);
        }
        self.trace
            .clone()
            .tool_attempt(name, key)
            .map_err(|_| ToolError::Transport)?;
        let result = self
            .prompt_home
            .as_deref()
            .ok_or("disabled")
            .and_then(|home| notes_prompts::execute(home, name, args));
        let (content, which, bytes, code) = match result {
            Ok(receipt) => (receipt.content, receipt.path, receipt.bytes, "ok"),
            Err(code) => (json!({"error":code,"message":message(code)}), None, 0, code),
        };
        self.trace
            .clone()
            .agent_prompt(name, which.as_deref(), bytes, code)
            .map_err(|_| ToolError::Transport)?;
        Ok(ToolResult {
            content,
            is_error: code != "ok",
        })
    }
}

struct Receipt {
    content: Value,
    path: Option<String>,
    bytes: u64,
}

fn message(code: &str) -> &'static str {
    match code {
        "invalid_arguments" => "Invalid tool arguments.",
        "disabled" => "This tool group is disabled.",
        "symlink" => "Symbolic links are not permitted.",
        "not_found" => "The prompt was not found.",
        "not_regular" => "Expected a private regular file or directory.",
        "invalid_prompt" => "A prompt must be nonblank and at most 32768 bytes.",
        "history" => "Prompt history could not be completed; read the current prompt before retrying.",
        _ => "Local storage is unavailable; read the current value before retrying.",
    }
}

/// Local names never pass into MCP policy, including when disabled. The
/// dispatcher above this router reserves attempt IDs and owns deadlines/caps.
#[derive(Clone)]
pub struct Local<H> {
    pub host: H,
    pub notes: Notes,
}

impl<H: ToolHost + Sync> ToolHost for Local<H> {
    async fn list_tools(&self) -> Result<Vec<ToolSpec>, ToolError> {
        self.host.list_tools().await
    }

    async fn call_tool(&self, name: &str, args: Value, key: &str) -> Result<ToolResult, ToolError> {
        if NAMES.contains(&name) {
            self.notes.call(name, &args, key)
        } else {
            self.host.call_tool(name, args, key).await
        }
    }
}
