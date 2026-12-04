//! T1: each call renders the saved connections into the app server's config
//! before `thread/start` and declares their namespaces (MCP connections, Task 3).
use super::*;
use std::collections::BTreeSet;

const EXAMPLE: &str = include_str!("../../../../../examples/bridge.example.toml");
const NOTION_URL: &str = "https://mcp.notion.com/mcp"; // lint-rules: allow-literal catalog URL fixture, never contacted
const USER_URL: &str = "https://mcp.example.test/mcp"; // lint-rules: allow-literal synthetic connection fixture, never contacted

/// The example config with a home whose `settings.toml` holds `overlay`.
fn config_with(home: &std::path::Path, overlay: &str) -> echo_config::BridgeConfig {
    std::fs::write(home.join("settings.toml"), overlay).unwrap();
    let text = format!("{EXAMPLE}\n[home]\ndir = '{}'\n", home.display());
    echo_config::BridgeConfig::from_toml_str(&text).unwrap()
}

fn trace_call<'a>(
    io: &'a mut Io,
    root: &std::path::Path,
) -> Call<'a, tokio::io::ReadHalf<tokio::io::DuplexStream>, tokio::io::WriteHalf<tokio::io::DuplexStream>> {
    let mut call = Call::new(io);
    let trace = crate::bridge_trace::Trace::open(&root.join("trace"), "chatgpt").unwrap();
    let catalog = echo_delegation::codex_dispatch::Catalog::new(vec![], &[]).unwrap();
    call.tool_trace = Some(crate::bridge_trace::ToolTrace::new(trace, &catalog));
    call
}

/// Answer the batch write and the reload; return the written edits.
async fn rendered(server: &mut Server) -> Value {
    let write_request = read(server).await;
    assert_eq!(write_request["method"], "config/batchWrite");
    write(server, json!({"id":write_request["id"],"result":{"status":"ok"}})).await;
    let reload = read(server).await;
    assert_eq!(reload["method"], "config/mcpServer/reload");
    write(server, json!({"id":reload["id"],"result":{}})).await;
    write_request["params"].clone()
}

fn namespaces(params: &Value) -> &Value {
    &params["config"]["features.code_mode.direct_only_tool_namespaces"]
}

#[tokio::test(start_paused = true)]
async fn call_start_writes_saved_connections_before_thread_start() {
    let root = tempfile::tempdir().unwrap();
    let overlay = format!(
        "[[connections]]\nname = 'docs'\nurl = '{USER_URL}'\napproval = 'read_only'\n\n[[connections]]\nname = 'notion'\n"
    );
    let config = config_with(root.path(), &overlay);
    let (mut io, mut server) = fixture();
    let client = async {
        let mut call = trace_call(&mut io, root.path());
        let options = Options {
            connections: Some(&config),
            ..options()
        };
        call.start(&options, vec![], "fixture-offer", deadline()).await.unwrap();
        let names = call.tool_trace.as_ref().unwrap().connection_names().clone();
        assert_eq!(names, BTreeSet::from(["docs".to_owned(), "notion".to_owned()]));
        call.stop(deadline()).await.unwrap();
    };
    let remote = async {
        let edits = rendered(&mut server).await;
        assert_eq!(
            edits,
            json!({"edits":[
                {"keyPath":"mcp_servers","mergeStrategy":"replace","value":{
                    "docs":{"url":USER_URL,"default_tools_approval_mode":"writes"},
                    "notion":{"url":NOTION_URL,"default_tools_approval_mode":"approve"}}},
                {"keyPath":"mcp_oauth_credentials_store","mergeStrategy":"replace","value":"file"},
                {"keyPath":"mcp_oauth_callback_port","mergeStrategy":"replace","value":8766}
            ]})
        );
        let params = start(&mut server).await;
        assert_eq!(params["config"].get("mcp_servers"), None);
        assert_eq!(
            namespaces(&params),
            &json!(["web", "functions", "mcp__docs", "mcp__notion"])
        );
        stop(&mut server).await;
    };
    tokio::join!(client, remote);
}

/// No saved list, or one the overlay rules refuse, renders no servers; the
/// catalog's namespaces are still declared so a connect needs only a reload.
#[tokio::test(start_paused = true)]
async fn call_start_without_saved_connections_clears_servers() {
    for overlay in ["", "[[connections]]\nname = 'Bad Name'\n"] {
        let root = tempfile::tempdir().unwrap();
        let config = config_with(root.path(), overlay);
        let (mut io, mut server) = fixture();
        let client = async {
            let mut call = trace_call(&mut io, root.path());
            let options = Options {
                connections: Some(&config),
                ..options()
            };
            call.start(&options, vec![], "fixture-offer", deadline()).await.unwrap();
            let names = call.tool_trace.as_ref().unwrap().connection_names().clone();
            assert_eq!(names, BTreeSet::from(["notion".to_owned()]));
            call.stop(deadline()).await.unwrap();
        };
        let remote = async {
            let edits = rendered(&mut server).await;
            assert_eq!(
                edits["edits"][0],
                json!({"keyPath":"mcp_servers","mergeStrategy":"replace","value":{}})
            );
            let params = start(&mut server).await;
            assert_eq!(namespaces(&params), &json!(["web", "functions", "mcp__notion"]));
            stop(&mut server).await;
        };
        tokio::join!(client, remote);
    }
}

/// A refused write fails the call before `thread/start`.
#[tokio::test(start_paused = true)]
async fn refused_connection_write_fails_before_thread_start() {
    let root = tempfile::tempdir().unwrap();
    let config = config_with(root.path(), "");
    let (mut io, mut server) = fixture();
    let client = async {
        let mut call = Call::new(&mut io);
        let options = Options {
            connections: Some(&config),
            ..options()
        };
        let result = call.start(&options, vec![], "fixture-offer", deadline()).await;
        assert_eq!(result, Err(Error::Unavailable));
    };
    let remote = async {
        let request = read(&mut server).await;
        assert_eq!(request["method"], "config/batchWrite");
        write(
            &mut server,
            json!({"id":request["id"],"error":{"code":-32600,"message":"fixture refusal"}}),
        )
        .await;
    };
    tokio::join!(client, remote);
}
