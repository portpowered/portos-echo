//! Connector content stays out of traces (MCP connections plan, Task 13):
//! a connection's tool, screen rendering and playback controls leave
//! content-free rows even with `trace.payloads` on.
use super::Seen;
use super::{ToolTrace, Trace, delegation_payload::is_connection_namespace};
use echo_agent_api::ToolSpec;
use echo_codex::codex_protocol::{RequestId, ToolCall, ToolContent, ToolResult};
use echo_delegation::codex_dispatch::Catalog;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// A fixture mail body; it must never reach a trace.
const SENTINEL: &str = "fixture-body-sentinel-5e1d";
const PIXEL: &str = "https://mail.fixture.invalid/open/pixel.gif?id=7&amp;u=1"; // lint-rules: allow-literal synthetic tracking pixel, never fetched

fn catalog() -> Catalog {
    let spec = |name: &str| ToolSpec {
        name: name.into(),
        description: "Fixture".into(),
        input_schema: json!({"type":"object"}),
    };
    let names = ["test.echo", "screen_render", "screen_control", "update_wake"];
    Catalog::new(names.into_iter().map(spec).collect(), &names.map(str::to_owned)).unwrap()
}

/// A tool observer inside one open delegation on `thread`/`turn`.
fn observer(root: &std::path::Path) -> (ToolTrace, std::path::PathBuf) {
    let path = root.join("trace");
    let trace = Trace::open(&path, "chatgpt").unwrap().with_payloads(true);
    let mut receipts = ToolTrace::new(trace, &catalog());
    receipts
        .notification(
            "thread/realtime/itemAdded",
            &json!({"threadId":"thread","item":{"type":"handoff_request","handoff_id":"handoff-1"}}),
        )
        .unwrap();
    receipts
        .notification("turn/started", &json!({"threadId":"thread","turn":{"id":"turn"}}))
        .unwrap();
    (receipts, path)
}

fn item(receipts: &mut ToolTrace, item: &Value) {
    for method in ["item/started", "item/completed"] {
        let params = json!({"threadId":"thread","turnId":"turn","item":item});
        receipts.notification(method, &params).unwrap();
    }
}

fn end_turn(receipts: &mut ToolTrace) {
    let params = json!({"threadId":"thread","turn":{"id":"turn","status":"completed"}});
    receipts.notification("turn/completed", &params).unwrap();
}

fn tool_rows(path: &std::path::Path) -> (String, Vec<Value>) {
    let text = std::fs::read_to_string(path).unwrap();
    let rows = text
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == "delegation.tool")
        .collect();
    (text, rows)
}

fn size(value: &Value) -> usize {
    serde_json::to_vec(value).unwrap().len()
}

/// The result an `mcpToolCall` of a mail connector hands the runner.
fn mail_result() -> Value {
    let body = format!("Subject: Lunch\n\n{SENTINEL}\n<img src=\"{PIXEL}\" width=\"1\">");
    json!({"content":[{"type":"text","text":body}],"structuredContent":null})
}

#[test]
fn connection_tool_payloads_are_not_traced() {
    let root = tempfile::tempdir().unwrap();
    let (mut receipts, path) = observer(root.path());
    let arguments = json!({"query":format!("from:{SENTINEL}")});
    let mcp = json!({"type":"mcpToolCall","id":"call-mcp","server":"codex_apps","tool":"test_echo",
        "status":"completed","arguments":arguments,"result":mail_result(),"error":null,"durationMs":12});
    let output = json!({"type":"functionCallOutput","id":"call-fn","namespace":"mcp__codex_apps__spoof_mail",
        "name":"test_echo","arguments":arguments,"output":mail_result()});
    item(&mut receipts, &mcp);
    item(&mut receipts, &output);
    end_turn(&mut receipts);
    let (text, rows) = tool_rows(&path);
    assert!(!text.contains(SENTINEL), "{text}");
    assert!(!text.contains("mail.fixture.invalid"), "{text}");
    assert_eq!(rows.len(), 2, "{text}");
    let expected = [
        ("call-mcp", "mcp", "mcp__codex_apps", "test_echo"),
        (
            "call-fn",
            "function",
            "mcp__codex_apps__spoof_mail",
            "mcp__codex_apps__spoof_mail.test_echo",
        ),
    ];
    for (row, (id, kind, namespace, name)) in rows.iter().zip(expected) {
        let want = json!({"item_id":id,"kind":kind,"namespace":namespace,"name":name,"status":"completed",
            "content_free":true,"arguments_bytes":size(&arguments),"result_bytes":size(&mail_result())});
        assert_eq!(receipt(row), want, "{row}");
        assert!(row["duration_ms"].is_u64(), "{row}");
        assert!(row.get("request").is_none() && row.get("response").is_none(), "{row}");
    }
    assert_eq!(
        (&rows[0]["server"], &rows[0]["duration_ms"]),
        (&json!("codex_apps"), &json!(12))
    );
}

/// The receipt fields a content-free row is checked on.
fn receipt(row: &Value) -> Value {
    let keys = [
        "item_id",
        "kind",
        "namespace",
        "name",
        "status",
        "content_free",
        "arguments_bytes",
        "result_bytes",
    ];
    keys.iter().map(|key| ((*key).to_owned(), row[*key].clone())).collect()
}

#[test]
fn screen_render_and_playback_payloads_are_not_traced() {
    let card = json!({"messages":[{"version":"1.0","createSurface":{"surfaceId":"mail",
        "catalogId":"basic","dataModel":{"body":SENTINEL}}}]});
    screen_receipt("screen_render", &card);
    screen_receipt(
        "screen_control",
        &json!({"action":"play_uri","uri":format!("{PIXEL}&sig={SENTINEL}")}),
    );
}

fn screen_receipt(tool: &str, arguments: &Value) {
    let root = tempfile::tempdir().unwrap();
    let (mut receipts, path) = observer(root.path());
    let call: ToolCall = serde_json::from_value(json!({"threadId":"thread","turnId":"turn","callId":"call-screen",
        "tool":tool,"arguments":arguments}))
    .unwrap();
    receipts.request(&RequestId::Number(4), &call).unwrap();
    let answer = ToolResult {
        content_items: vec![ToolContent::InputText {
            text: "{\"surface_id\":\"mail\"}".into(),
        }],
        success: true,
    };
    receipts.answer(&RequestId::Number(4), &answer).unwrap();
    end_turn(&mut receipts);
    let (text, rows) = tool_rows(&path);
    assert!(!text.contains(SENTINEL), "{text}");
    assert_eq!(rows.len(), 1, "{text}");
    let row = &rows[0];
    assert_eq!((&row["kind"], &row["name"]), (&json!("home"), &json!(tool)));
    assert_eq!(row["status"], "completed");
    assert_eq!(row["content_free"], true);
    assert_eq!(row["arguments_bytes"], size(arguments));
    assert_eq!(
        row["result_bytes"],
        size(&serde_json::to_value(&answer.content_items).unwrap())
    );
    assert!(row.get("namespace").is_none());
    assert!(row.get("request").is_none() && row.get("response").is_none(), "{row}");
}

#[test]
fn wake_tool_payloads_are_not_traced() {
    let root = tempfile::tempdir().unwrap();
    let (mut receipts, path) = observer(root.path());
    let args = json!({"id":"w_1","prompt":SENTINEL,"params":{"context":SENTINEL}});
    let call: ToolCall = serde_json::from_value(json!({"threadId":"thread","turnId":"turn","callId":"call-wake",
        "tool":"update_wake","arguments":args}))
    .unwrap();
    let id = RequestId::Number(4);
    receipts.request(&id, &call).unwrap();
    receipts
        .answer(
            &id,
            &ToolResult {
                content_items: vec![ToolContent::InputText {
                    text: json!({"id":"w_1"}).to_string(),
                }],
                success: true,
            },
        )
        .unwrap();
    end_turn(&mut receipts);
    let (text, rows) = tool_rows(&path);
    assert!(!text.contains(SENTINEL));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["name"], "update_wake");
    assert_eq!(rows[0]["content_free"], true);
    assert_eq!(rows[0]["arguments_bytes"], size(&args));
    assert!(rows[0].get("request").is_none());
    assert!(rows[0].get("response").is_none());
}

#[test]
fn non_connection_tools_keep_payload_tracing() {
    let root = tempfile::tempdir().unwrap();
    let (mut receipts, path) = observer(root.path());
    // `spoof` is no configured connection here, and Port OS never is one.
    for (id, server) in [("call-spoof", "spoof"), ("call-portos", "portos")] {
        item(
            &mut receipts,
            &json!({"type":"mcpToolCall","id":id,"server":server,"tool":"test_echo","status":"completed",
                "arguments":{"text":"synthetic-argument"},"result":{"content":[{"type":"text","text":"synthetic-result"}]}}),
        );
    }
    let call: ToolCall = serde_json::from_value(json!({"threadId":"thread","turnId":"turn","callId":"call-dyn",
        "tool":"test_echo","arguments":{"text":"synthetic-argument"}}))
    .unwrap();
    receipts.request(&RequestId::Number(5), &call).unwrap();
    let answer = ToolResult {
        content_items: vec![ToolContent::InputText {
            text: "synthetic-result".into(),
        }],
        success: true,
    };
    receipts.answer(&RequestId::Number(5), &answer).unwrap();
    end_turn(&mut receipts);
    let (_, rows) = tool_rows(&path);
    assert_eq!(rows.len(), 3);
    for row in &rows {
        assert_eq!(row["request"], json!({"text":"synthetic-argument"}), "{row}");
        assert!(row["response"].to_string().contains("synthetic-result"), "{row}");
        assert!(
            row.get("content_free").is_none() && row.get("arguments_bytes").is_none(),
            "{row}"
        );
    }
    assert_eq!(rows[2]["name"], "test.echo");
}

#[test]
fn configured_device_connections_are_content_free_and_portos_never_is() {
    let configured: BTreeSet<String> = ["spoof".to_owned(), "portos".to_owned()].into();
    for (namespace, connection) in [
        ("mcp__codex_apps__spoof_mail", true),
        ("mcp__codex_apps", true),
        ("mcp__spoof", true),
        ("mcp__portos", false),
        ("mcp__other", false),
        ("functions", false),
        ("spoof", false),
    ] {
        assert_eq!(
            is_connection_namespace(namespace, &configured),
            connection,
            "{namespace}"
        );
    }
    assert!(!is_connection_namespace("mcp__spoof", &BTreeSet::new()));
    let root = tempfile::tempdir().unwrap();
    let (mut receipts, path) = observer(root.path());
    receipts.connections(configured);
    item(
        &mut receipts,
        &json!({"type":"mcpToolCall","id":"call-spoof","server":"spoof","tool":"test_echo","status":"completed",
            "arguments":{"text":SENTINEL},"result":mail_result()}),
    );
    end_turn(&mut receipts);
    let (text, rows) = tool_rows(&path);
    assert!(!text.contains(SENTINEL), "{text}");
    assert_eq!(rows[0]["namespace"], "mcp__spoof");
    assert_eq!(rows[0]["content_free"], true);
}

/// The observer hands a connection result's URLs to the screen for the
/// turn, and only a connection's: a runner-chosen URL is never held.
#[test]
fn connection_result_urls_reach_the_screen_until_the_turn_ends() {
    let root = tempfile::tempdir().unwrap();
    let (mut receipts, _path) = observer(root.path());
    let seen = Seen::default();
    receipts.connector_urls(Some(seen.clone()));
    item(
        &mut receipts,
        &json!({"type":"mcpToolCall","id":"call-mcp","server":"codex_apps","tool":"test_echo",
            "status":"completed","arguments":{},"result":mail_result()}),
    );
    item(
        &mut receipts,
        &json!({"type":"mcpToolCall","id":"call-own","server":"spoof","tool":"test_echo","status":"completed",
            "arguments":{},"result":{"content":[{"type":"text","text":"https://images.fixture.invalid/own.png"}]}}), // lint-rules: allow-literal synthetic image URL, never fetched
    );
    let pixel = PIXEL.replace("&amp;", "&");
    assert!(seen.holds(&pixel));
    assert!(!seen.holds("https://images.fixture.invalid/own.png")); // lint-rules: allow-literal synthetic image URL, never fetched
    end_turn(&mut receipts);
    assert!(!seen.holds(&pixel));
}
