//! T3 tool declarations observed at the M4 model boundary.
use super::*;
use std::io::Write;
use tokio::process::Command;

pub(super) fn declaration_path(root: &Path) -> std::path::PathBuf {
    root.join("model-declarations.json")
}

#[derive(Clone, Copy)]
pub(super) struct Fixture {
    pub(super) configured: bool,
}

impl Fixture {
    pub(super) fn configure(self, root: &Path) -> Result<(), String> {
        let path = root.join("bridge.toml");
        let text = std::fs::read_to_string(&path).map_err(|_| "B0: missing M4 config")?;
        let text = text.replace("model = \"gpt-5.4\"\n", "");
        let text = if self.configured {
            text
        } else {
            let (prefix, rest) = text.split_once("[[mcp.server]]").ok_or("B0: missing M4 MCP section")?;
            let (_, suffix) = rest.split_once("[screen]").ok_or("B0: missing M4 screen section")?;
            format!("{prefix}[mcp]\nserver = []\n\n[screen]{suffix}")
        };
        echo_config::BridgeConfig::from_toml_str(&text).map_err(|error| error.to_string())?;
        std::fs::write(path, text).map_err(|_| "B0: cannot write parity config".into())
    }

    pub(super) fn check(
        self,
        trace: &mut Trace,
        snapshot: &Value,
        mcp: &echo_spoof_mcp::Snapshot,
    ) -> Result<(), String> {
        if self.configured {
            return receipts::merge_mode(trace, snapshot, mcp, false, false);
        }
        if snapshot["external"] != 0
            || snapshot["appends"] != json!(["delegation-local"])
            || !mcp.calls.is_empty()
            || trace.records.iter().any(|row| row["event"] == "item/tool/call")
        {
            return Err("B0: default inspection issued a tool call or missed its native append".into());
        }
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "T3 requires the default prebuilt bridge and pinned hassmic-host"]
async fn t3_codex_tool_declarations_match_default_cli_and_configured_catalog() {
    let options = tests::options();
    let mut command = Command::new(options.bridge.as_ref().unwrap());
    command.args(["codex", "tools", "--json"]).kill_on_drop(true);
    let (cli, default, configured) = tokio::join!(
        async { command.output().await.unwrap() },
        Box::pin(capture(&options, false)),
        Box::pin(capture(&options, true)),
    );
    assert!(cli.status.success(), "{}", String::from_utf8_lossy(&cli.stderr));
    let mut cli: Value = serde_json::from_slice(&cli.stdout).unwrap();
    // The CLI reads under the Echo config, whose exec role adds the shell and
    // image tools; the M4 world has no exec role (B2, ADR 0049).
    assert_eq!(
        without_exec_role(&mut cli),
        EXEC_ROLE.len(),
        "the CLI declares the exec role's tools once"
    );
    let mut default = default.unwrap();
    let configured = configured.unwrap();
    // The sim serves the screen, which adds the face tools; the CLI has no screen.
    assert_eq!(
        without_faces(&mut default),
        FACES.len(),
        "the served screen offers each face tool once"
    );
    let mut bridge_cli = default.clone();
    assert_eq!(without_local_tools(&mut bridge_cli, &WAKES), WAKES.len());
    assert_eq!(
        cli, bridge_cli,
        "CLI and default model declarations differ outside the timer owner"
    );
    for observed in [&default, &configured] {
        assert!(declarations(observed).all(|tool| !is_wrapper(tool) && tool["defer_loading"] != true));
    }
    let mcp = ["test_echo", "test_requires_approval", "test_wait", "ui_show_emotion"];
    let is_mcp = |tool: &Value| tool["name"].as_str().is_some_and(|name| mcp.contains(&name));
    let mut observed: Vec<_> = declarations(&configured)
        .filter(|tool| is_mcp(tool))
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    observed.sort_unstable();
    assert_eq!(observed, mcp);
    let mut common = configured.clone();
    for namespace in common.as_array_mut().unwrap() {
        if namespace["name"] == "functions" {
            namespace["tools"].as_array_mut().unwrap().retain(|tool| !is_mcp(tool));
        }
    }
    assert_eq!(
        without_faces(&mut common),
        FACES.len(),
        "the served screen offers each face tool once"
    );
    assert_eq!(common, default, "configured MCP changed the default declarations");
    writeln!(
        std::io::stdout(),
        "CODEX_TOOL_PARITY default={} configured={} semantic_diff=[] exec_only=0 direct_receipt=test.echo/tool-local",
        declarations(&default).count(),
        declarations(&configured).count()
    )
    .unwrap();
}

async fn capture(options: &Options, configured: bool) -> Result<Value, String> {
    if crate::lab_validate::load(&options.scenarios[0])?["id"] != "m4-spoof-tool" {
        return Err("B0: expected M4 scenario".into());
    }
    let mut case = Case {
        parity: Some(Fixture { configured }),
        ..Case::default()
    };
    let result = tokio::time::timeout(
        Duration::from_secs(23),
        Box::pin(async {
            case.start(options, false).await?;
            case.speak().await
        }),
    )
    .await;
    let cleanup = case.close().await.map_err(|error| case.failure(&error));
    let (completion, timing) = result
        .map_err(|_| case.failure(&format!("B0: M4 timed out (configured={configured})")))?
        .map_err(|error| case.failure(&error))?;
    cleanup?;
    if completion["run_id"] != "run-1" || timing.played != 9600 {
        return Err(case.failure("B0: M4 did not play the expected reply"));
    }
    Ok(case.snapshot["declarations"].take())
}

/// Every declared tool: a namespace contributes its tools, a top-level tool itself.
fn declarations(namespaces: &Value) -> impl Iterator<Item = &Value> {
    namespaces
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|tool| match tool["tools"].as_array() {
            Some(nested) => nested.iter().collect(),
            None => vec![tool],
        })
}

/// The served screen's face tools: `show_emotion` and the emote library (ADR 0054).
const FACES: [&str; 5] = ["show_emotion", "list_emotes", "get_emote", "save_emote", "remove_emote"];
const WAKES: [&str; 7] = [
    "set_timer",
    "set_schedule",
    "update_wake",
    "list_wakes",
    "cancel_wake",
    "start_loop",
    "stop_loop",
    "watch",
];

/// Drop the screen's face tool declarations; returns how many were dropped.
fn without_faces(namespaces: &mut Value) -> usize {
    without_local_tools(namespaces, &FACES)
}

fn without_local_tools(namespaces: &mut Value, own: &[&str]) -> usize {
    let mut dropped = 0;
    for namespace in namespaces.as_array_mut().unwrap() {
        if let Some(tools) = namespace["tools"].as_array_mut() {
            let before = tools.len();
            tools.retain(|tool| !tool["name"].as_str().is_some_and(|name| own.contains(&name)));
            dropped += before - tools.len();
        }
    }
    dropped
}

/// The tools the exec role's environment adds to the Echo's declarations:
/// `view_image` reads through it, so it is on only with the exec role.
const EXEC_ROLE: [&str; 3] = ["exec_command", "write_stdin", "view_image"];

/// Drop the exec role's tools, top level or namespaced; returns how many.
fn without_exec_role(declarations: &mut Value) -> usize {
    let is_exec = |tool: &Value| tool["name"].as_str().is_some_and(|name| EXEC_ROLE.contains(&name));
    let top = declarations.as_array_mut().unwrap();
    let before = top.len();
    top.retain(|tool| !is_exec(tool));
    let mut dropped = before - top.len();
    for namespace in top.iter_mut() {
        if let Some(tools) = namespace["tools"].as_array_mut() {
            let before = tools.len();
            tools.retain(|tool| !is_exec(tool));
            dropped += before - tools.len();
        }
    }
    dropped
}

fn is_wrapper(tool: &Value) -> bool {
    matches!(tool["name"].as_str(), Some("exec" | "wait"))
}
