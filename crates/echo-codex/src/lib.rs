//! Settings for an isolated, client-tool-only pinned Codex app-server thread.
//! Wire adaptation, bounded request bookkeeping and asynchronous stream IO.
//! Explicit process generations with private state and bounded restart.
pub mod codex_codec;
pub mod codex_io;
pub mod codex_protocol;
pub mod codex_rpc;
pub mod codex_supervisor;
use serde::Serialize;
use serde_json::{Value, json};

/// A bridge-owned tool. Its arguments and result remain owned by its caller.
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DynamicTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// The minimal thread/start surface, adapted from the pinned generated schema.
// OpenAI Codex, Copyright 2025 OpenAI; Apache-2.0 (see ../NOTICE).
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSettings {
    ephemeral: bool,
    approval_policy: &'static str,
    sandbox: &'static str,
    environments: Vec<Value>,
    dynamic_tools: Vec<DynamicTool>,
    config: Value,
}

impl ThreadSettings {
    /// Disable built-in execution tools and preserve exactly the caller's tools.
    #[must_use]
    pub fn new(dynamic_tools: Vec<DynamicTool>) -> Self {
        Self {
            ephemeral: true,
            approval_policy: "never",
            sandbox: "read-only",
            environments: Vec::new(),
            dynamic_tools,
            config: json!({
                "features.view_image": false,
                "features.shell_tool": false,
                "features.unified_exec": false,
                "features.multi_agent": false,
                "features.multi_agent_v2": false,
                "agents.enabled": false,
                "features.goals": false,
                "tools.experimental_request_user_input.enabled": false,
                "tools.update_plan.enabled": false,
                // Every catalog model is code-mode-only. `functions` is the pin's
                // namespace for the caller's tools and `web` holds `web.run`, the
                // only search path for these models: declared directly they need no
                // code-mode host, which the Echo's install does not have. gpt-6.2-*
                // reserve `web.run` and refuse a direct one (HTTP 400), so the
                // bridge's default delegate model is gpt-6.1-sol.
                "features.code_mode.direct_only_tool_namespaces": DIRECT_WITH_SEARCH,
                "web_search": "live",
                "mcp_servers": {},
                "skills.include_instructions": false,
            }),
        }
    }
    /// Adapt the caller's validated bridge mode without a config-crate dependency.
    /// Disabled search also leaves `web` out of the direct namespaces.
    #[must_use]
    pub fn with_web_search(mut self, mode: &str) -> Self {
        self.config["web_search"] = mode.into();
        self.config["features.code_mode.direct_only_tool_namespaces"] = direct_namespaces(mode).into();
        self
    }

    /// With a workspace, select the exec role's environment and turn on Codex's
    /// shell and file tools, which run there as the exec uid (B2, ADR 0049).
    #[must_use]
    pub fn with_exec_environment(mut self, cwd: Option<&str>) -> Self {
        let Some(cwd) = cwd else {
            return self;
        };
        self.environments = vec![json!({"environmentId": EXEC_ENVIRONMENT_ID, "cwd": cwd})];
        self.config["features.shell_tool"] = true.into();
        self.config["features.unified_exec"] = true.into();
        self
    }

    /// Codex's own default for every tool switch this crate sets, keeping only
    /// the search mode, its direct namespaces and the empty MCP table: the
    /// reference the B2 parity oracle compares the Echo's declarations with.
    #[must_use]
    pub fn with_codex_defaults(mut self) -> Self {
        const KEEP: [&str; 3] = [
            "web_search",
            "features.code_mode.direct_only_tool_namespaces",
            "mcp_servers",
        ];
        if let Some(config) = self.config.as_object_mut() {
            config.retain(|key, _| KEEP.contains(&key.as_str()));
        }
        self
    }
}

/// The id the exec role's environment is registered under in the core.
pub const EXEC_ENVIRONMENT_ID: &str = "echo";

/// Put a thread on the exec environment under the external sandbox policy
/// before its first turn.
///
/// # Errors
/// Returns the app server's refusal or a transport failure.
pub async fn use_external_sandbox<R, W>(io: &mut codex_io::RpcIo<R, W>, thread: &str) -> Result<(), codex_rpc::RpcError>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    let params = json!({"threadId": thread, "sandboxPolicy": external_sandbox_policy()});
    let request = io.begin_request("thread/settings/update", &params)?;
    io.wait_reply(&request).await.map(drop)
}

/// The sandbox policy a thread with the exec environment runs under: the exec
/// role's uid and resource limits contain the tools, not Codex's own sandbox,
/// which the Echo cannot apply. The tools get internet (owner, 2026-12-01).
#[must_use]
pub fn external_sandbox_policy() -> Value {
    json!({"type": "externalSandbox", "networkAccess": "enabled"})
}

const DIRECT_WITH_SEARCH: [&str; 2] = ["web", "functions"];
const DIRECT_WITHOUT_SEARCH: [&str; 1] = ["functions"];

/// The code-mode namespaces declared directly for a web-search mode.
#[must_use]
pub fn direct_namespaces(mode: &str) -> Vec<&'static str> {
    if mode == "disabled" {
        DIRECT_WITHOUT_SEARCH.to_vec()
    } else {
        DIRECT_WITH_SEARCH.to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_search_changes_only_the_mode_and_its_direct_namespaces() {
        for mode in ["live", "cached", "disabled"] {
            let tool = DynamicTool {
                name: "test_echo".into(),
                description: "Echo".into(),
                input_schema: json!({"type":"object"}),
            };
            for tools in [vec![], vec![tool]] {
                let mut expected = serde_json::to_value(ThreadSettings::new(tools.clone())).unwrap();
                expected["config"]["web_search"] = mode.into();
                let direct = if mode == "disabled" {
                    json!(["functions"])
                } else {
                    json!(["web", "functions"])
                };
                expected["config"]["features.code_mode.direct_only_tool_namespaces"] = direct;
                assert_eq!(
                    serde_json::to_value(ThreadSettings::new(tools).with_web_search(mode)).unwrap(),
                    expected
                );
            }
        }
    }

    #[test]
    fn thread_settings_preserve_empty_and_nonempty_caller_tools() -> Result<(), serde_json::Error> {
        let empty = serde_json::to_value(ThreadSettings::new(vec![]))?;
        assert_eq!(empty["dynamicTools"], json!([]));
        assert_eq!(empty["ephemeral"], true);
        assert_eq!(empty["approvalPolicy"], "never");
        assert_eq!(empty["sandbox"], "read-only");
        assert_eq!(empty["environments"], json!([]));
        assert_eq!(empty["config"]["mcp_servers"], json!({}));
        assert_eq!(empty["config"]["features.shell_tool"], false);
        assert_eq!(empty["config"]["features.unified_exec"], false);
        assert_eq!(
            empty["config"],
            json!({
                "features.view_image": false,
                "features.shell_tool": false,
                "features.unified_exec": false,
                "features.multi_agent": false,
                "features.multi_agent_v2": false,
                "agents.enabled": false,
                "features.goals": false,
                "tools.experimental_request_user_input.enabled": false,
                "tools.update_plan.enabled": false,
                "features.code_mode.direct_only_tool_namespaces": ["web", "functions"],
                "web_search": "live",
                "mcp_servers": {},
                "skills.include_instructions": false,
            })
        );
        let tool = DynamicTool {
            name: "echo_test".into(),
            description: "Synthetic echo".into(),
            input_schema: json!({"type": "object"}),
        };
        let configured = serde_json::to_value(ThreadSettings::new(vec![tool.clone()]))?;
        assert_eq!(configured["dynamicTools"], json!([tool]));
        Ok(())
    }

    #[test]
    fn exec_environment_selects_one_environment_and_only_the_shell_switches() -> Result<(), serde_json::Error> {
        let plain = serde_json::to_value(ThreadSettings::new(vec![]))?;
        let off = serde_json::to_value(ThreadSettings::new(vec![]).with_exec_environment(None))?;
        assert_eq!(off, plain);
        let exec = serde_json::to_value(ThreadSettings::new(vec![]).with_exec_environment(Some("/home/workspace")))?;
        assert_eq!(
            exec["environments"],
            json!([{"environmentId": "echo", "cwd": "/home/workspace"}])
        );
        let mut expected = plain.clone();
        expected["environments"] = exec["environments"].clone();
        expected["config"]["features.shell_tool"] = true.into();
        expected["config"]["features.unified_exec"] = true.into();
        assert_eq!(exec, expected);
        assert_eq!(exec["sandbox"], "read-only");
        assert_eq!(exec["approvalPolicy"], "never");
        assert_eq!(
            external_sandbox_policy(),
            json!({"type": "externalSandbox", "networkAccess": "enabled"})
        );
        Ok(())
    }

    #[test]
    fn codex_defaults_drop_every_switch_but_search_and_mcp() -> Result<(), serde_json::Error> {
        let echo = ThreadSettings::new(vec![]).with_web_search("disabled");
        let stock = serde_json::to_value(echo.with_exec_environment(Some("/w")).with_codex_defaults())?;
        assert_eq!(
            stock["config"],
            json!({
                "web_search": "disabled",
                "features.code_mode.direct_only_tool_namespaces": ["functions"],
                "mcp_servers": {},
            })
        );
        assert_eq!(stock["environments"], json!([{"environmentId": "echo", "cwd": "/w"}]));
        Ok(())
    }
}
