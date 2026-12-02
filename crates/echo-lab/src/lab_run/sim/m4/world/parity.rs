//! T3 tool declarations observed at the M4 model boundary.
use super::*;
use std::io::Write;
use tokio::process::Command;

#[derive(Clone, Copy)]
pub(super) struct Fixture {
    pub(super) configured: bool,
    embedded: bool,
}

impl Fixture {
    pub(super) fn configure(self, root: &Path, origin: &str, command: &mut Command) -> Result<(), String> {
        let path = root.join("bridge.toml");
        let text = std::fs::read_to_string(&path).map_err(|_| "B0: missing M4 config")?;
        let text = text.replace("model = \"gpt-5.4\"\n", "");
        let mut text = if self.configured {
            text
        } else {
            let (prefix, rest) = text.split_once("[[mcp.server]]").ok_or("B0: missing M4 MCP section")?;
            let (_, suffix) = rest.split_once("[screen]").ok_or("B0: missing M4 screen section")?;
            format!("{prefix}[screen]{suffix}")
        };
        if self.embedded {
            text.push_str("launch = 'embedded'\n");
            crate::lab_run::sim::m2::codex::config::embedded_environment(command, origin);
        }
        std::fs::write(path, text).map_err(|_| "B0: cannot write parity config".into())
    }

    pub(super) fn check(
        self,
        trace: &mut Trace,
        snapshot: &Value,
        mcp: &echo_spoof_mcp::Snapshot,
    ) -> Result<(), String> {
        if self.configured {
            let mut ordinary = snapshot.clone();
            ordinary
                .as_object_mut()
                .ok_or("B0: malformed provider snapshot")?
                .remove("declarations");
            return receipts::merge_mode(trace, &ordinary, mcp, false, false);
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
#[ignore = "T3 requires the feature-on bridge, matching Codex child and pinned hassmic-host"]
async fn t3_b0_codex_tool_declarations_match_same_release_child() {
    let options = tests::options();
    let mut command = Command::new(options.bridge.as_ref().unwrap());
    command.args(["codex", "tools", "--json"]).kill_on_drop(true);
    let (cli, default_child, default_embed, configured_child, configured_embed) = tokio::join!(
        async { command.output().await.unwrap() },
        Box::pin(capture(&options, false, false)),
        Box::pin(capture(&options, false, true)),
        Box::pin(capture(&options, true, false)),
        Box::pin(capture(&options, true, true)),
    );
    assert!(cli.status.success(), "{}", String::from_utf8_lossy(&cli.stderr));
    let cli: Value = serde_json::from_slice(&cli.stdout).unwrap();
    assert_eq!(cli, default_embed, "CLI and embedded default declarations differ");
    assert_parity(default_child, &default_embed);
    assert_parity(configured_child, &configured_embed);
    writeln!(
        std::io::stdout(),
        "B0_TOOL_PARITY default={} configured={} semantic_diff=[] exec_only=0 direct_receipt=test.echo/tool-local",
        declarations(&default_embed).count(),
        declarations(&configured_embed).count()
    )
    .unwrap();
}

async fn capture(options: &Options, configured: bool, embedded: bool) -> Value {
    assert_eq!(
        crate::lab_validate::load(&options.scenarios[0]).unwrap()["id"],
        "m4-spoof-tool"
    );
    let mut case = Case {
        parity: Some(Fixture { configured, embedded }),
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
    let cleanup = case.close().await;
    let (completion, timing) = result
        .expect("B0: M4 journey timed out")
        .unwrap_or_else(|error| panic!("{}", case.failure(&error)));
    cleanup.unwrap_or_else(|error| panic!("{}", case.failure(&error)));
    assert_eq!(completion["run_id"], "run-1");
    assert_eq!(timing.played, 9600);
    case.snapshot["declarations"].take()
}

fn declarations(namespaces: &Value) -> impl Iterator<Item = &Value> {
    namespaces
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|namespace| namespace["tools"].as_array().unwrap())
}

fn assert_parity(mut child: Value, embedded: &Value) {
    assert_eq!(exec_wrappers(&child), ["exec", "wait"], "child wrapper set differs");
    assert!(
        exec_wrappers(embedded).is_empty(),
        "embedded declaration exposes a code-mode wrapper"
    );
    assert!(
        declarations(embedded).all(|tool| tool["defer_loading"] != true),
        "embedded declaration is deferred"
    );
    // This mutation reuses the real child observation to seed both wrappers.
    assert_ne!(
        &child, embedded,
        "the parity comparison must reject the unfiltered child"
    );
    for namespace in child.as_array_mut().unwrap() {
        if namespace["name"] == "functions" {
            namespace["tools"]
                .as_array_mut()
                .unwrap()
                .retain(|tool| !is_wrapper(tool));
        }
    }
    assert_eq!(&child, embedded, "model-facing declaration objects differ");
}

fn exec_wrappers(namespaces: &Value) -> Vec<&str> {
    let mut wrappers: Vec<_> = declarations(namespaces)
        .filter(|tool| is_wrapper(tool))
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    wrappers.sort_unstable();
    wrappers
}

fn is_wrapper(tool: &Value) -> bool {
    matches!(tool["name"].as_str(), Some("exec" | "wait"))
}
