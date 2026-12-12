use super::*;
use echo_agent_api::ToolSpec;

fn catalog() -> Catalog {
    Catalog::new(
        vec![ToolSpec {
            name: "test.echo".into(),
            description: "Echo".into(),
            input_schema: json!({"type":"object"}),
        }],
        &["test.echo".into()],
    )
    .unwrap()
}

#[test]
fn receipts_keep_exact_correlations_and_shared_run_without_payloads() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("trace");
    let trace = Trace::open(&path, "api_key").unwrap();
    let mut request = ToolTrace::new(trace.clone(), &catalog());
    let mut effect = trace.clone();
    let call: ToolCall = serde_json::from_value(json!({"threadId":"t:é", "turnId":"turn", "callId":"call",
        "tool":"test_echo", "arguments":{"text":"private argument"}}))
    .unwrap();
    trace.tool_run(Some("run-1")).unwrap();
    request.request(&RequestId::Number(7), &call).unwrap();
    effect.tool_attempt("test.echo", "4:t:é4:turn4:call").unwrap();
    trace.tool_run(None).unwrap();
    effect.tool_attempt("test.echo", "4:t:é4:turn4:next").unwrap();
    let raw = std::fs::read_to_string(path).unwrap();
    assert!(!raw.contains("private argument"));
    let mut rows: Vec<serde_json::Value> = raw.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    for row in &mut rows {
        row["elapsed_ms"] = json!(0);
    }
    let expected = json!({"event":"tools/call","name":"test.echo","thread_id":"t:é","turn_id":"turn",
        "call_id":"call","run_id":"run-1","elapsed_ms":0,"provider_auth_mode":"api_key"});
    let mut requested = expected.clone();
    requested["event"] = json!("item/tool/call");
    requested["request_id"] = json!(7);
    let mut idle = expected.clone();
    idle.as_object_mut().unwrap().remove("run_id");
    idle["call_id"] = json!("next");
    assert_eq!(rows, vec![requested, expected, idle]);
}

#[test]
fn a_result_that_hands_the_model_an_image_leaves_its_size_and_never_the_frame() {
    use echo_codex::codex_protocol::ToolContent;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("trace");
    let trace = Trace::open(&path, "api_key").unwrap();
    let mut receipts = ToolTrace::new(trace, &catalog());
    for (request, call) in [(7, "call-1"), (8, "call-2")] {
        let call: ToolCall = serde_json::from_value(json!({"threadId":"thread", "turnId":"turn",
            "callId":call, "tool":"test_echo", "arguments":{}}))
        .unwrap();
        receipts.request(&RequestId::Number(request), &call).unwrap();
    }
    let text = ToolContent::InputText { text: "{}".into() };
    let image = ToolContent::InputImage {
        image_url: "data:image/jpeg;base64,/9j/2Q==".into(),
    };
    let with_image = ToolResult {
        content_items: vec![text, image],
        success: true,
    };
    receipts.answer(&RequestId::Number(7), &with_image).unwrap();
    let text_only = ToolResult {
        content_items: vec![ToolContent::InputText { text: "{}".into() }],
        success: true,
    };
    receipts.answer(&RequestId::Number(8), &text_only).unwrap();
    let raw = std::fs::read_to_string(path).unwrap();
    assert!(!raw.contains("/9j/2Q=="));
    let mut rows: Vec<serde_json::Value> = raw
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|row| row["event"] == "item/tool/image")
        .collect();
    assert_eq!(rows.len(), 1);
    rows[0]["elapsed_ms"] = json!(0);
    assert_eq!(
        rows[0],
        json!({"event":"item/tool/image","name":"test.echo","thread_id":"thread","turn_id":"turn",
            "call_id":"call-1","request_id":7,"success":true,
            "images":[{"type":"inputImage","media_type":"image/jpeg","bytes":4}],
            "elapsed_ms":0,"provider_auth_mode":"api_key"})
    );
}

#[test]
fn interrupt_receipts_reject_unsafe_ids_and_record_only_matching_correlation() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("trace");
    let trace = Trace::open(&path, "api_key").unwrap();
    trace.tool_run(Some("run-1")).unwrap();
    let mut receipts = ToolTrace::new(trace, &catalog());
    let mut turn = TurnInterrupt {
        thread_id: "thread".into(),
        turn_id: "turn".into(),
    };
    receipts.interrupt("turn/interrupt", &turn).unwrap();
    turn.turn_id = "private\nvalue".into();
    assert_eq!(receipts.interrupt("turn/interrupt", &turn), Err(Error::Decode));
    let mut row: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    row["elapsed_ms"] = json!(0);
    assert_eq!(
        row,
        json!({"event":"turn/interrupt","thread_id":"thread","turn_id":"turn",
        "run_id":"run-1","elapsed_ms":0,"provider_auth_mode":"api_key"})
    );
}

#[test]
fn uncatalogued_alias_produces_no_receipt() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("trace");
    let mut receipts = ToolTrace::new(Trace::open(&path, "api_key").unwrap(), &catalog());
    let call: ToolCall = serde_json::from_value(json!({
        "threadId":"t","turnId":"u","callId":"c","tool":"test_wait","arguments":{}
    }))
    .unwrap();
    receipts.request(&RequestId::Number(1), &call).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), b"");
}

#[test]
fn invalid_keys_and_unknown_names_cannot_leak_into_receipts() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("trace");
    let mut trace = Trace::open(&path, "api_key").unwrap();
    for key in [
        "",
        "01:t1:u1:c",
        "1:t1:u1:cEXTRA",
        "1:é1:u1:c",
        "0:1:u1:c",
        "1:t1:u1:\n",
    ] {
        assert_eq!(trace.tool_attempt("test.echo", key), Err(Error::Trace), "{key:?}");
    }
    let mut request = ToolTrace::new(trace.clone(), &catalog());
    let mut call: ToolCall = serde_json::from_value(json!({"threadId":"t", "turnId":"u", "callId":"c",
        "tool":"private-model-name", "arguments":{"text":"private argument"}}))
    .unwrap();
    request.request(&RequestId::Number(1), &call).unwrap();
    call.tool = "tool_00".into();
    request.request(&RequestId::Number(1), &call).unwrap();
    call.tool = "test_wait".into();
    request.request(&RequestId::Number(1), &call).unwrap();
    call.tool = "test_echo__c1".into();
    request.request(&RequestId::Number(1), &call).unwrap();
    call.tool = "test_echo".into();
    assert_eq!(
        request.request(&RequestId::Text("x".repeat(257)), &call),
        Err(Error::Decode)
    );
    call.turn_id = "invalid\nturn".into();
    assert_eq!(request.request(&RequestId::Number(1), &call), Err(Error::Decode));
    assert_eq!(std::fs::read(path).unwrap(), b"");
}

#[tokio::test(start_paused = true)]
async fn receipts_portos_ordinals_preserve_attempt_order_and_exact_safe_envelopes() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("trace");
    let trace = Trace::open(&path, "api_key").unwrap();
    trace.tool_run(Some("run-1")).unwrap();
    let receipts = PortosReceipts::new(trace, "portos".into());
    receipts.catalog(2).unwrap();
    assert_eq!(receipts.attempt("endpoint_query", "invalid"), Err(Error::Trace));
    let first = receipts.attempt("endpoint_query", "1:t1:u1:a").unwrap();
    let second = receipts.attempt("endpoint_list", "1:t1:u1:b").unwrap();
    assert_eq!((first, second), (1, 2));
    receipts.complete("endpoint_list", second, false).unwrap();
    receipts.complete("endpoint_query", first, true).unwrap();
    let rows: Vec<serde_json::Value> = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|row| serde_json::from_str(row).unwrap())
        .collect();
    assert_eq!(
        rows,
        vec![
            json!({"event":"mcp.tools_list.completed","server":"portos","outcome":"success","count":2,"elapsed_ms":0,"provider_auth_mode":"api_key"}),
            json!({"event":"tools/call","name":"endpoint_query","thread_id":"t","turn_id":"u","call_id":"a","run_id":"run-1","elapsed_ms":0,"provider_auth_mode":"api_key"}),
            json!({"event":"tools/call","name":"endpoint_list","thread_id":"t","turn_id":"u","call_id":"b","run_id":"run-1","elapsed_ms":0,"provider_auth_mode":"api_key"}),
            json!({"event":"mcp.tool.completed","server":"portos","name":"endpoint_list","outcome":"error","attempt_count":2,"elapsed_ms":0,"provider_auth_mode":"api_key"}),
            json!({"event":"mcp.tool.completed","server":"portos","name":"endpoint_query","outcome":"success","attempt_count":1,"elapsed_ms":0,"provider_auth_mode":"api_key"}),
        ]
    );
}
