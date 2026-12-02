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
            format!("{prefix}[mcp]\nserver = []\n\n[screen]{suffix}")
        };
        if self.embedded {
            text.push_str("launch = 'embedded'\n");
            crate::lab_run::sim::m2::codex::config::embedded_environment(command, origin);
        }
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
    let [default_child, default_embed, configured_child, configured_embed] =
        [default_child, default_embed, configured_child, configured_embed].map(Result::unwrap);
    assert_eq!(cli, default_embed, "CLI and embedded default declarations differ");
    for (child, embedded) in [(&default_child, &default_embed), (&configured_child, &configured_embed)] {
        assert_eq!(compare(child, embedded), Ok(()));
        // Use the observed child declaration as the result of restoring both wrappers.
        assert_eq!(
            compare(child, child),
            Err("embedded declaration exposes a code-mode wrapper")
        );
    }
    writeln!(
        std::io::stdout(),
        "B0_TOOL_PARITY default={} configured={} semantic_diff=[] exec_only=0 direct_receipt=test.echo/tool-local",
        declarations(&default_embed).count(),
        declarations(&configured_embed).count()
    )
    .unwrap();
}

async fn capture(options: &Options, configured: bool, embedded: bool) -> Result<Value, String> {
    if crate::lab_validate::load(&options.scenarios[0])?["id"] != "m4-spoof-tool" {
        return Err("B0: expected M4 scenario".into());
    }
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
    let cleanup = case.close().await.map_err(|error| case.failure(&error));
    let (completion, timing) = result
        .map_err(|_| {
            case.failure(&format!(
                "B0: M4 timed out (configured={configured}, embedded={embedded})"
            ))
        })?
        .map_err(|error| case.failure(&error))?;
    cleanup?;
    if completion["run_id"] != "run-1" || timing.played != 9600 {
        return Err(case.failure("B0: M4 did not play the expected reply"));
    }
    Ok(case.snapshot["declarations"].take())
}

fn declarations(namespaces: &Value) -> impl Iterator<Item = &Value> {
    namespaces
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|namespace| namespace["tools"].as_array().unwrap())
}

fn compare(child: &Value, embedded: &Value) -> Result<(), &'static str> {
    if exec_wrappers(child) != ["exec", "wait"] {
        return Err("child wrapper set differs");
    }
    if !exec_wrappers(embedded).is_empty() {
        return Err("embedded declaration exposes a code-mode wrapper");
    }
    if declarations(embedded).any(|tool| tool["defer_loading"] == true) {
        return Err("embedded declaration is deferred");
    }
    let mut child = child.clone();
    for namespace in child.as_array_mut().unwrap() {
        if namespace["name"] == "functions" {
            namespace["tools"]
                .as_array_mut()
                .unwrap()
                .retain(|tool| !is_wrapper(tool));
        }
    }
    assert_eq!(&child, embedded, "model-facing declaration objects differ");
    Ok(())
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
