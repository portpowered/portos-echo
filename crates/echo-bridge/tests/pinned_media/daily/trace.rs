//! T3: configured bridge executable, real WebRTC peer and local provider/MCP.
use super::*;
use std::io::Write as _;
use tokio::{
    io::AsyncReadExt as _,
    net::{TcpListener, TcpStream},
};
use voice::{
    api_home,
    runner_skills::{acknowledge_cut, admit_journey, drive_peer, tick_clock},
};

#[tokio::test]
async fn t3_pinned_tools_configured_trace_and_exact_append_with_real_media() {
    journey(false).await;
}

#[tokio::test]
async fn t3_pinned_tools_configured_failed_result_and_interrupted_zero_append_with_real_media() {
    journey(true).await;
}

async fn journey(negative: bool) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    tokio::time::timeout(Duration::from_secs(25), Box::pin(exercise(root, negative)))
        .await
        .map_err(|_| {
            let events: Vec<_> = std::fs::read_to_string(root.join("trace"))
                .unwrap_or_default()
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .filter_map(|row| row["event"].as_str().map(str::to_owned))
                .collect();
            format!("delegation trace fixture deadline: {events:?}")
        })
        .unwrap();
}

async fn exercise(root: &Path, negative: bool) {
    let spoof = echo_spoof_mcp::Spoof::start(echo_spoof_mcp::Options::default())
        .await
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = configure_executable(root, &listener, &spoof);
    if negative {
        spoof.set_fault(echo_spoof_mcp::Fault::Http500).unwrap();
    }
    let mut provider = Provider::start().await;
    let mut bridge = voice::launch(root, &provider.origin);
    let (mut satellite, mut stdin, mut peer, mut stdout) = Box::pin(admit_journey(
        root,
        &listener,
        &config,
        &mut bridge,
        &mut provider.input,
        &mut provider.output,
    ))
    .await;
    let refused = drive_delegation(root, &mut provider, negative, &mut peer, (&mut stdin, &mut stdout)).await;
    drop(stdin);
    finish_bridge(bridge, stdout, &mut satellite).await;
    peer.close();
    check(root, &spoof, negative);
    drop(api_home(&config).unwrap());
    provider.finish_call(&refused).await;
    provider.close().await;
    spoof.shutdown().await.unwrap();
}

async fn drive_delegation(
    root: &Path,
    provider: &mut Provider,
    negative: bool,
    peer: &mut LivePeer,
    (stdin, stdout): (&mut tokio::process::ChildStdin, &mut Lines),
) -> Value {
    // Keep the embedded app server's simulated timers moving until the turn settles.
    tokio::select! {
        snapshot = drive_peer(peer, inspect(root, provider, negative)) => snapshot,
        () = tick_clock(stdin, stdout) => unreachable!("clock driver ended"),
    }
}

async fn finish_bridge(bridge: tokio::process::Child, stdout: Lines, satellite: &mut TcpStream) {
    acknowledge_cut(satellite).await;
    let result = bridge.wait_with_output().await.unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    drop(stdout);
    satellite.read_to_end(&mut Vec::new()).await.unwrap();
}

fn configure_executable(root: &Path, listener: &TcpListener, spoof: &echo_spoof_mcp::Spoof) -> CodexConfig {
    let config = voice::configure(root, listener.local_addr().unwrap().port());
    let path = root.join("bridge.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    let url = spoof.url();
    let mcp = format!(
        "[[mcp.server]]\nname = 'spoof'\nurl = '{url}'\nauth = 'none'\n\
        allow_tools = ['test.echo', 'test.wait', 'test.requires_approval', 'ui.show_emotion']"
    );
    let text = text
        .replace("daily_request_cap = 500", "daily_request_cap = 1")
        .replace("[mcp]\nserver = []", &mcp)
        .replace("\n[codex]\n", "\n[codex]\nmodel = 'gpt-5.4'\n");
    let loaded = echo_config::BridgeConfig::from_toml_str(&text).unwrap();
    assert_eq!(loaded.agent.daily_request_cap, 1);
    assert_eq!(loaded.codex.model.as_deref(), Some("gpt-5.4"));
    assert_eq!(loaded.mcp.server[0].url, url);
    std::fs::write(path, text).unwrap();
    config
}

fn check(root: &Path, spoof: &echo_spoof_mcp::Spoof, negative: bool) {
    assert_trace(
        root,
        "observed",
        if negative { "failed" } else { "completed" },
        "completed",
    );
    assert_trace(root, "refused", "absent", "interrupted");
    assert_eq!(spoof.snapshot().unwrap().calls.len(), 1);
    assert_eq!(
        spoof.snapshot().unwrap().calls[0].args,
        json!({"text":"delegated echo"})
    );
}

async fn inspect(root: &Path, provider: &mut Provider, negative: bool) -> Value {
    provider.cycle_result("observed", false, negative).await;
    assert_eq!(provider.read().await, json!({"append":"observed"}));
    receipt(root, "delegation.resolved").await;
    append(
        provider,
        Some(if negative {
            "I couldn't call test echo."
        } else {
            "test echo: delegated echo"
        }),
    )
    .await;
    let refused = interrupted(root, provider).await;
    append(provider, None).await;
    refused
}

async fn append(provider: &mut Provider, text: Option<&str>) {
    provider.send(json!({"append_receipts":true})).await;
    let expected = text.map_or_else(
        || json!([]),
        |text| {
            json!([{
                "type":"delegation.context.append","delegation_item_id":"observed",
                "content":[{"type":"input_text","text":text}]
            }])
        },
    );
    let observed = provider.read().await;
    assert_eq!(observed, json!({"append_receipts":expected}));
    writeln!(std::io::stdout(), "{observed}").unwrap();
}

fn assert_trace(root: &Path, id: &str, tool_status: &str, outcome: &str) {
    let own = |event: &str| {
        rows(root, event)
            .into_iter()
            .filter(|row| row["delegation_id"] == id)
            .collect::<Vec<_>>()
    };
    let created = own("delegation.created");
    let resolved = own("delegation.resolved");
    assert_eq!(created.len(), 1);
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0]["outcome"], outcome);
    assert_eq!(resolved[0]["handback"], "unobserved");
    assert_eq!(resolved[0]["run_id"], "run-1");
    assert_eq!(resolved[0]["thread_id"], created[0]["thread_id"]);
    let tools = own("delegation.tool");
    assert_tools(&tools, &resolved[0], tool_status);
    for row in tools.iter().chain(created.iter()).chain(resolved.iter()) {
        writeln!(std::io::stdout(), "{row}").unwrap();
    }
}

fn assert_tools(tools: &[Value], resolved: &Value, tool_status: &str) {
    if tool_status == "absent" {
        assert_eq!(tools.len(), 0);
        assert_eq!(resolved["tool_counts"], json!({}));
        assert!(resolved.get("answer").is_none());
    } else {
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["kind"], "mcp");
        assert_eq!(tools[0]["name"], "test.echo");
        assert_eq!(tools[0]["status"], tool_status);
        assert_eq!(tools[0]["request"], json!({"text":"delegated echo"}));
        assert_eq!(tools[0]["thread_id"], resolved["thread_id"]);
        assert_eq!(tools[0]["turn_id"], resolved["turn_id"]);
        assert_eq!(resolved["tool_counts"], json!({"mcp":1}));
        assert_eq!(
            resolved["answer"]["text"],
            if tool_status == "failed" {
                "I couldn't call test echo."
            } else {
                "test echo: delegated echo"
            }
        );
    }
}
