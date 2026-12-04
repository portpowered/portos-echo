//! T3 component exception: production admission/catalog/dispatcher/router/files,
//! memory JSONL app-server and controlled media, no remote service or hardware.
//! The agent home's local tools are the prompt tools; the notes tools retired (B6).
use super::*;
use crate::{
    bridge_codex::{ToolBudget, ToolSession},
    bridge_notes::{Local, NAMES, Notes},
    bridge_trace::Trace,
};
use echo_agent_api::{ToolError, ToolHost, ToolResult, ToolSpec};
use echo_config::{AgentTools, HomeConfig};
use echo_delegation::codex_dispatch::Catalog;
use serde_json::Value;

const RETIRED: [&str; 3] = ["notes_list", "notes_read", "notes_write"];

#[derive(Clone)]
struct NoMcp;
impl ToolHost for NoMcp {
    fn list_tools(&self) -> impl Future<Output = Result<Vec<ToolSpec>, ToolError>> {
        std::future::ready(Ok(vec![]))
    }
    fn call_tool(&self, _: &str, _: Value, _: &str) -> impl Future<Output = Result<ToolResult, ToolError>> {
        std::future::poll_fn(|_| unreachable!("local calls must never reach MCP"))
    }
}

fn home(root: &std::path::Path, prompts: bool) -> HomeConfig {
    HomeConfig {
        dir: root.join("home"),
        agent_tools: AgentTools { notes: true, prompts },
    }
}

fn catalog(notes: &Notes) -> Catalog {
    Catalog::with_local(vec![], &[], notes.specs(), &NAMES).unwrap()
}

async fn opened(server: &mut Server, thread: &str, expected: &Catalog) {
    let request = read(server).await;
    assert_eq!(request["method"], "thread/start");
    assert_eq!(
        request["params"]["dynamicTools"],
        serde_json::to_value(expected.tools()).unwrap()
    );
    write(server, json!({"id":request["id"],"result":{"thread":{"id":thread}}})).await;
    let request = read(server).await;
    assert_eq!(request["method"], "thread/realtime/start");
    assert_eq!(request["params"]["threadId"], thread);
    notification(
        server,
        "thread/realtime/sdp",
        json!({"threadId":thread,"sdp":"fixture-answer"}),
    )
    .await;
    write(server, json!({"id":request["id"],"result":{}})).await;
    notification(server, "turn/started", json!({"threadId":thread,"turn":{"id":"turn"}})).await;
}

async fn tool(server: &mut Server, thread: &str, id: &str, name: &str, args: Value) -> Value {
    write(
        server,
        json!({"id":id,"method":"item/tool/call","params":{
            "threadId":thread,"turnId":"turn","callId":id,"tool":name,"arguments":args
        }}),
    )
    .await;
    let response = read(server).await;
    assert_eq!(response["id"], id);
    response["result"].clone()
}

fn result(content: &Value) -> Value {
    json!({"success":true,"contentItems":[{"type":"inputText","text":content.to_string()}]})
}

fn refused(text: &str) -> Value {
    json!({"success":false,"contentItems":[{"type":"inputText","text":text}]})
}

async fn settled<R, W, P, H>(session: &mut ToolSession<'_, '_, R, W, P, H>)
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
    P: MediaPeer,
    H: ToolHost + 'static,
{
    loop {
        match session.next().await.unwrap().into_parts().0 {
            Some(Event::ReplyDone { text }) => {
                assert_eq!(text, "done");
                return;
            }
            Some(Event::Other | Event::TurnStarted { .. } | Event::TurnCompleted { .. }) => (),
            _ => unreachable!("unexpected session event"),
        }
    }
}

async fn closed(server: &mut Server, thread: &str) {
    notification(
        server,
        "turn/completed",
        json!({"threadId":thread,"turn":{"id":"turn"}}),
    )
    .await;
    notification(
        server,
        "thread/realtime/transcript/done",
        json!({"threadId":thread,"role":"assistant","text":"done"}),
    )
    .await;
    let request = read(server).await;
    assert_eq!(request["method"], "thread/realtime/stop");
    notification(server, "thread/realtime/closed", json!({"threadId":thread})).await;
    write(server, json!({"id":request["id"],"result":{}})).await;
}

async fn drive(io: &mut Io, notes: &Notes, trace: &Trace) {
    let (peer, _, _audio) = peer(true, None);
    let mut call = MediaCall::new(io, peer);
    call.trace_tools(trace.clone(), &catalog(notes), None, None);
    call.start(&options(), catalog(notes).tools().to_vec(), deadline())
        .await
        .unwrap();
    let host = Local {
        host: NoMcp,
        notes: notes.clone(),
    };
    let mut session = ToolSession::new(&mut call, host, catalog(notes), ToolBudget::new(100, || Ok(0))).unwrap();
    settled(&mut session).await;
    drop(session);
    call.close(deadline()).await.unwrap();
}

async fn scripted(home: Option<&HomeConfig>, trace: &Trace, steps: Vec<(&str, Value, Value)>) {
    let notes = Notes::new(home, trace.clone());
    let (mut io, mut server) = fixture();
    let client = drive(&mut io, &notes, trace);
    let remote = async {
        opened(&mut server, "thread", &catalog(&notes)).await;
        for (index, (name, args, expected)) in steps.into_iter().enumerate() {
            assert_eq!(
                tool(&mut server, "thread", &format!("call-{index}"), name, args).await,
                expected
            );
        }
        closed(&mut server, "thread").await;
    };
    tokio::join!(client, remote);
}

/// Every local name, and every retired notes name, forged where nothing is offered.
fn forged() -> Vec<(&'static str, Value, Value)> {
    NAMES
        .into_iter()
        .chain(RETIRED)
        .map(|name| {
            (
                name,
                json!({"which":"voice","path":"x.md","content":"forged"}),
                refused("tool request refused"),
            )
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn t3_agent_tools_disabled_or_absent_home_forged_requests_have_zero_effects() {
    let root = tempfile::tempdir().unwrap();
    let trace = Trace::open(&root.path().join("trace"), "api_key").unwrap();
    let home = home(root.path(), false);
    scripted(Some(&home), &trace, forged()).await;
    scripted(None, &trace, forged()).await;
    assert!(!home.dir.exists());
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
}

#[tokio::test(start_paused = true)]
async fn t3_agent_tools_replay_refusal_and_receipts_without_payload_markers() {
    let root = tempfile::tempdir().unwrap();
    let home = home(root.path(), true);
    let trace = Trace::open(&root.path().join("trace"), "api_key").unwrap();
    let marker = "AGENT_PROMPT_PRIVATE_MARKER";
    let written = json!({"which":"voice","bytes":marker.len(),"applies":"next_conversation"});
    let notes = Notes::new(Some(&home), trace.clone());
    let (mut io, mut server) = fixture();
    let client = drive(&mut io, &notes, &trace);
    let remote = async {
        opened(&mut server, "thread", &catalog(&notes)).await;
        let args = json!({"which":"voice","content":marker});
        assert_eq!(
            tool(&mut server, "thread", "write", "prompt_write", args.clone()).await,
            result(&written)
        );
        assert_eq!(
            tool(&mut server, "thread", "write", "prompt_write", args).await,
            refused("stale or duplicate tool request")
        );
        assert_eq!(
            tool(&mut server, "thread", "read", "prompt_read", json!({"which":"voice"})).await,
            result(&json!({"which":"voice","bytes":marker.len(),"content":marker}))
        );
        closed(&mut server, "thread").await;
    };
    tokio::join!(client, remote);
    let text = std::fs::read_to_string(root.path().join("trace")).unwrap();
    assert_eq!(text.matches(marker).count(), 0);
    let rows: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|row: &Value| row["event"] == "agent.tool")
        .collect();
    assert_eq!(rows.len(), 2);
    for (row, name) in rows.iter().zip(["prompt_write", "prompt_read"]) {
        assert_eq!(
            *row,
            json!({"event":"agent.tool","elapsed_ms":row["elapsed_ms"],"provider_auth_mode":"api_key",
            "tool":name,"which":"voice","bytes":marker.len(),"result":"ok"})
        );
    }
    assert!(!home.dir.join("notes").exists());
}

#[tokio::test(start_paused = true)]
async fn t3_agent_tools_stale_thread_and_completed_turn_cannot_write() {
    for status in [None, Some("interrupted")] {
        let root = tempfile::tempdir().unwrap();
        let home = home(root.path(), true);
        let trace = Trace::open(&root.path().join("trace"), "api_key").unwrap();
        let notes = Notes::new(Some(&home), trace.clone());
        let (mut io, mut server) = fixture();
        let client = drive(&mut io, &notes, &trace);
        let remote = async {
            opened(&mut server, "thread", &catalog(&notes)).await;
            let args = json!({"which":"voice","content":"stale"});
            assert_eq!(
                tool(&mut server, "old-thread", "old", "prompt_write", args.clone()).await,
                json!({"success":false,"contentItems":[]})
            );
            let mut turn = json!({"id":"turn"});
            if let Some(status) = status {
                turn["status"] = status.into();
            }
            notification(&mut server, "turn/completed", json!({"threadId":"thread","turn":turn})).await;
            assert_eq!(
                tool(&mut server, "thread", "late", "prompt_write", args).await,
                refused("stale or duplicate tool request")
            );
            closed(&mut server, "thread").await;
        };
        tokio::join!(client, remote);
        assert!(!home.dir.exists());
    }
}
