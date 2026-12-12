//! T3 functional: production configured owner, typed Codex, fake media, and loopback MCP.
use crate::{Error, bridge_voice::Configured};
use echo_link::fake::{FakeConnector, Observer};
use echo_media::PeerState;
use serde_json::{Value, json};
use std::{
    io::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::watch,
};

mod clock;
mod fixture;
mod peer;
mod portos_unlinked;
mod settings;
mod trace_exits;
mod trace_failures;
mod trace_isolation;
use super::test_media::Media;
use super::test_observers::{Screen, ready, screen_address, screen_state, trace};
use fixture::Fixture;
use peer::{Launcher, Peer, Scenario};

const OBSERVATION_TIMEOUT: Duration = Duration::from_secs(30);

async fn result(fixture: &Fixture) -> Value {
    loop {
        if let Some(result) = fixture.peer.results.lock().unwrap().first().cloned() {
            return result;
        }
        tokio::task::yield_now().await;
    }
}

fn media(closed: &Arc<AtomicUsize>) -> Media {
    Media {
        state: watch::channel(PeerState::New).0,
        closed: closed.clone(),
        setup: OnceLock::new(),
        lost: Arc::default(),
    }
}

async fn generation(
    fixture: &Fixture,
    config: echo_config::BridgeConfig,
    generation: usize,
    accepted: Option<bool>,
) -> Value {
    let generations = fixture.peer.started.load(Ordering::SeqCst) + 1;
    fixture.peer.results.lock().unwrap().clear();
    let observer = Observer::default();
    let closed = Arc::new(AtomicUsize::new(0));
    let (stop, stopping) = tokio::sync::oneshot::channel();
    let path = fixture.directory.path().join("tool-trace");
    let prepared = Configured::new(config, path.clone(), ([127, 0, 0, 1], 0).into())
        .unwrap()
        .with_launch(crate::bridge_voice::fixture_launch());
    let work = fixture.launch(prepared.execute(
        FakeConnector::new(observer.clone()),
        async || Ok(media(&closed)),
        vec![],
        async {
            stopping.await.unwrap();
        },
    ));
    let inspect = async {
        let address = screen_address(&path, generation).await;
        let mut screen = ready(address).await;
        observer.wake("tool fixture", vec![]);
        if let Some(accepted) = accepted {
            loop {
                let state = screen_state(&mut screen).await;
                if state["state"] == "approval" {
                    approve(address, &state, accepted).await;
                    break;
                }
            }
        }
        let output = result(fixture).await;
        wait_resolution(fixture).await;
        stop.send(()).unwrap();
        while !observer
            .commands()
            .iter()
            .any(|command| matches!(command, echo_link::fake::Command::Cut(_)))
        {
            tokio::task::yield_now().await;
        }
        observer.finish(Ok(()));
        output
    };
    let (outcome, output) = Box::pin(tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        tokio::join!(work, inspect)
    }))
    .await
    .unwrap();
    assert_eq!(outcome, Ok(()));
    assert_eq!(closed.load(Ordering::SeqCst), 1);
    assert_eq!(observer.commands().last(), Some(&echo_link::fake::Command::Close));
    fixture.released(generations);
    output
}

async fn wait_resolution(fixture: &Fixture) {
    let expected = match fixture.peer.scenario {
        Scenario::Trace | Scenario::EarlyTool | Scenario::TraceApproval => 1,
        Scenario::Isolation => 2,
        _ => return,
    };
    let path = fixture.directory.path().join("tool-trace");
    while trace(&path)
        .iter()
        .filter(|row| row["event"] == "delegation.resolved")
        .count()
        < expected
    {
        tokio::task::yield_now().await;
    }
}

async fn approve(address: SocketAddr, state: &Value, accepted: bool) {
    let action = json!({"action":if accepted { "approve" } else { "deny" }, "id":state["id"]});
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let body = action.to_string();
    stream.write_all(format!("POST /actions?token=synthetic-screen-pair HTTP/1.1\r\nHost: local\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 204"), "{response}");
}

#[tokio::test]
async fn codex_configured_tools_correlate_catalog_mcp_and_persist_no_replay() {
    let fixture = Fixture::new(Scenario::Echo);
    let spoof = echo_spoof_mcp::Spoof::start(echo_spoof_mcp::Options::default())
        .await
        .unwrap();
    let config = fixture.config(Some(spoof.url()));
    let first = generation(&fixture, config.clone(), 0, None).await;
    assert_eq!(
        first,
        json!({"contentItems":[{"type":"inputText","text":"[{\"text\":\"delegated echo\",\"type\":\"text\"}]"}],"success":true})
    );
    assert_eq!(
        receipts(&fixture),
        vec![
            receipt("item/tool/call", "test.echo"),
            receipt("tools/call", "test.echo")
        ]
    );
    let second = generation(&fixture, config, 1, None).await;
    assert_eq!(
        second,
        json!({"contentItems":[{"type":"inputText","text":"tool request denied"}],"success":false})
    );
    let snapshot = spoof.snapshot().unwrap();
    assert_eq!(
        snapshot
            .calls
            .iter()
            .map(|c| (c.name.as_str(), c.count))
            .collect::<Vec<_>>(),
        [("test.echo", 1)]
    );
    assert_eq!(snapshot.requests.iter().filter(|r| r.method == "tools/list").count(), 2);
    assert_eq!(
        receipts(&fixture),
        vec![
            receipt("item/tool/call", "test.echo"),
            receipt("tools/call", "test.echo"),
            receipt("item/tool/call", "test.echo")
        ]
    );
    spoof.shutdown().await.unwrap();
}

#[tokio::test]
async fn codex_configured_tools_approval_denial_has_no_mcp_and_acceptance_has_one_attempt() {
    for accepted in [false, true] {
        let fixture = Fixture::new(Scenario::Approval);
        let spoof = echo_spoof_mcp::Spoof::start(echo_spoof_mcp::Options::default())
            .await
            .unwrap();
        let output = generation(&fixture, fixture.config(Some(spoof.url())), 0, Some(accepted)).await;
        assert_eq!(output["success"], false);
        assert_eq!(spoof.snapshot().unwrap().calls.len(), usize::from(accepted));
        let mut expected = vec![receipt("item/tool/call", "test.requires_approval")];
        if accepted {
            expected.push(receipt("tools/call", "test.requires_approval"));
        }
        assert_eq!(receipts(&fixture), expected);
        if accepted {
            assert!(output.to_string().contains("approval_required"));
        } else {
            assert!(output.to_string().contains("tool request denied"));
        }
        spoof.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn codex_configured_tools_exhausted_call_admission_never_opens_media_or_model() {
    let fixture = Fixture::new(Scenario::Echo);
    let spoof = echo_spoof_mcp::Spoof::start(echo_spoof_mcp::Options::default())
        .await
        .unwrap();
    let mut config = fixture.config(Some(spoof.url()));
    config.agent.daily_request_cap = 0;
    let observer = Observer::default();
    let prepared = Configured::new(
        config,
        fixture.directory.path().join("trace"),
        ([127, 0, 0, 1], 0).into(),
    )
    .unwrap()
    .with_launch(crate::bridge_voice::fixture_launch());
    let (stop, stopping) = tokio::sync::oneshot::channel();
    let work = fixture.launch(prepared.execute(
        FakeConnector::new(observer.clone()),
        async || -> Result<Media, Error> { unreachable!("over-cap admission cannot create a peer") },
        vec![],
        async {
            stopping.await.unwrap();
        },
    ));
    let inspect = async {
        let address = screen_address(&fixture.directory.path().join("trace"), 0).await;
        let _screen = ready(address).await;
        observer.wake("refused", vec![]);
        // The refused wake ends on the device and the bridge stays up.
        let refusal = echo_link::fake::Command::FailRun(echo_link::RunFailure::Unavailable);
        while !observer.commands().contains(&refusal) {
            tokio::task::yield_now().await;
        }
        stop.send(()).unwrap();
    };
    let (result, ()) = Box::pin(tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        tokio::join!(work, inspect)
    }))
    .await
    .unwrap();
    assert_eq!(result, Ok(()));
    assert_eq!(spoof.snapshot().unwrap(), echo_spoof_mcp::Snapshot::default());
    assert!(fixture.peer.results.lock().unwrap().is_empty());
    assert_eq!(
        fixture
            .peer
            .requests
            .lock()
            .unwrap()
            .iter()
            .map(|request| request["method"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["account/read"]
    );
    fixture.released(1);
    spoof.shutdown().await.unwrap();
}

fn receipts(fixture: &Fixture) -> Vec<Value> {
    let raw = std::fs::read_to_string(fixture.directory.path().join("tool-trace")).unwrap();
    assert!(!raw.contains("delegated echo"), "tool arguments leaked into trace");
    raw.lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| matches!(row["event"].as_str(), Some("item/tool/call" | "tools/call")))
        .map(|mut row| {
            assert!(row["elapsed_ms"].is_u64());
            row["elapsed_ms"] = json!(0);
            row
        })
        .collect()
}

fn receipt(event: &str, name: &str) -> Value {
    let mut value = json!({"event":event,"name":name,"thread_id":"fixture-thread","turn_id":"fixture-turn",
        "call_id":"fixture-call","run_id":"run-1","elapsed_ms":0,"provider_auth_mode":"chatgpt"});
    if event == "item/tool/call" {
        value["request_id"] = json!("fixture-tool");
    }
    value
}

#[tokio::test]
async fn delegation_trace_configured_search_and_mcp_complete_once_with_payload_switch() {
    for (payloads, mode) in [
        (true, Scenario::Trace),
        (false, Scenario::Trace),
        (true, Scenario::EarlyTool),
        (false, Scenario::EarlyTool),
    ] {
        let fixture = Fixture::new(mode);
        let spoof = echo_spoof_mcp::Spoof::start(echo_spoof_mcp::Options::default())
            .await
            .unwrap();
        let mut config = fixture.config(Some(spoof.url()));
        config.mcp.server[0].name = "spoof-trace".into();
        config.trace.payloads = payloads;
        let output = generation(&fixture, config, 0, None).await;
        assert_eq!(output["success"], true);
        assert_eq!(
            spoof
                .snapshot()
                .unwrap()
                .calls
                .iter()
                .map(|call| call.count)
                .sum::<u64>(),
            1
        );
        let raw = std::fs::read_to_string(fixture.directory.path().join("tool-trace")).unwrap();
        let mut rows: Vec<Value> = raw
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .filter(|row: &Value| {
                row["event"]
                    .as_str()
                    .is_some_and(|event| event.starts_with("delegation."))
            })
            .collect();
        assert_eq!(rows.len(), 4);
        rows[1..3].sort_by_key(|row| row["kind"] != "web_search");
        assert_eq!(rows[0]["event"], "delegation.created");
        assert_eq!(rows[1]["kind"], "web_search");
        assert_eq!(rows[1]["name"], "web_search");
        assert_eq!(rows[1]["result_count"], 1);
        assert_eq!(rows[2]["kind"], "mcp");
        assert_eq!(rows[2]["name"], "test.echo");
        assert_eq!(rows[2]["server"], "spoof-trace");
        assert_eq!(rows[2]["call_id"], "fixture-call");
        assert_eq!(rows[2]["request_id"], "fixture-tool");
        assert_trace_metadata(&rows);
        assert_trace_payloads(&raw, &rows, payloads);
        for row in rows {
            use std::io::Write;
            writeln!(std::io::stdout(), "{row}").unwrap();
        }
        spoof.shutdown().await.unwrap();
    }
}

fn assert_trace_metadata(rows: &[Value]) {
    for row in &rows[1..3] {
        assert_eq!(row["status"], "completed");
        assert!(row["duration_ms"].is_u64());
        assert_eq!(row["turn_id"], "fixture-turn");
        assert_eq!(row["thread_id"], "fixture-thread");
    }
    assert_eq!(rows[3]["event"], "delegation.resolved");
    assert_eq!(rows[3]["outcome"], "completed");
    assert_eq!(rows[3]["tool_counts"], json!({"mcp":1,"web_search":1}));
    assert_eq!(rows[3]["handback"], "unobserved");
}

fn assert_trace_payloads(raw: &str, rows: &[Value], payloads: bool) {
    assert!(!raw.contains("synthetic-account"));
    assert!(!raw.contains("synthetic-auth"));
    for seed in [
        "synthetic-query-7",
        "http://127.0.0.1/synthetic-source",
        "synthetic-result-7",
        "delegated echo",
    ] {
        assert_eq!(raw.contains(seed), payloads, "{seed}");
    }
    if payloads {
        assert_eq!(rows[1]["response"]["results"][0]["account_id"], "[redacted]");
        assert_eq!(rows[2]["request"], json!({"text":"delegated echo"}));
        assert_eq!(rows[3]["answer"], json!({"text":"synthetic-result-7"}));
    } else {
        for row in rows {
            for key in ["task", "request", "response", "answer"] {
                assert!(row.get(key).is_none());
            }
        }
    }
}
