//! Run an embedded generation inside the probe's loopback-only namespace.
use echo_codex::{
    DynamicTool, ThreadSettings,
    codex_protocol::{
        Account, AccountRead, AccountReadResult, LoginResult, Message, RealtimeStart, ThreadId, ThreadStartResult,
        ToolCall, ToolContent, ToolResult, TurnInterrupt,
    },
    codex_supervisor::{HomeMode, LocalHome, ProcessError, Supervisor, SupervisorConfig},
};
use echo_codex_embed::Embedded;
use serde_json::{Value, json};
use std::{
    error::Error,
    io::{BufRead, Write},
    path::PathBuf,
    time::Duration,
};

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

#[path = "codex_journey/image_edit.rs"]
mod image_edit;

pub fn run(config: &str) -> Result {
    let config: Value = serde_json::from_str(config)?;
    let case = config["case"].as_str().ok_or("missing case")?;
    let home = PathBuf::from(config["home"].as_str().ok_or("missing home")?);
    let mut settings = SupervisorConfig::new(home);
    settings.config_overrides = serde_json::from_value(config["overrides"].clone())?;
    if image_edit::selected(case) {
        settings.home_mode = HomeMode::Chatgpt;
        let home = LocalHome::reserve(&settings)?;
        image_edit::seed_auth(home.path(), &config["auth"])?;
    }
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_stack_size(8 * 1024 * 1024)
        .enable_all()
        .build()?
        .block_on(Box::pin(probe(settings, case, &config)))
}

async fn probe(settings: SupervisorConfig, case: &str, config: &Value) -> Result {
    let home = SupervisorConfig::new(settings.codex_home.clone());
    let mut supervisor = Supervisor::new_local(settings, Embedded)?;
    supervisor.start().await?;
    if case == "happy" {
        voice_catalog(&mut supervisor).await?;
    }
    let report = if case == "drop" {
        drop_active(supervisor).await?;
        json!({"dropped": true})
    } else {
        let result = tokio::time::timeout(Duration::from_secs(20), async {
            if ["call-", "sideband-", "responses-"]
                .into_iter()
                .any(|prefix| case.starts_with(prefix))
            {
                failure(&mut supervisor, case).await
            } else if image_edit::selected(case) {
                image_edit::journey(&mut supervisor, &home.codex_home, config).await
            } else {
                journey(&mut supervisor, case).await
            }
        })
        .await;
        supervisor.shutdown().await?;
        assert!(matches!(supervisor.io(), Err(ProcessError::Unavailable)));
        drop(supervisor);
        result??
    };
    let _lease = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(lease) = LocalHome::reserve(&home) {
                return lease;
            }
            tokio::task::yield_now().await;
        }
    })
    .await?;
    signal(&format!("RUST_REPORT={report}"), "shutdown-observed")
}

async fn voice_catalog(supervisor: &mut Supervisor) -> Result {
    let io = supervisor.io()?;
    let request = io.begin_request("thread/realtime/listVoices", &json!({}))?;
    let result = io.wait_reply(&request).await?;
    let listed = result["voices"]["v3"].as_array().ok_or("missing v3 voice catalog")?;
    for voice in [
        "arbor", "breeze", "cove", "ember", "juniper", "maple", "sol", "spruce", "vale", "miko", "himari", "hanul",
        "leher",
    ] {
        assert!(
            listed.iter().any(|item| item == voice),
            "{voice} is not listed: {listed:?}"
        );
    }
    assert!(!listed.iter().any(|item| item == "alloy"), "{listed:?}");
    writeln!(std::io::stdout(), "V3_VOICE_CATALOG={}", result["voices"]["v3"])?;
    Ok(())
}

async fn drop_active(mut supervisor: Supervisor) -> Result {
    sign_in(&mut supervisor).await?;
    let tid = start_thread(&mut supervisor).await?;
    let io = supervisor.io()?;
    let id = io.begin_request(
        "thread/realtime/start",
        &RealtimeStart::new(&tid, "v=0\r\ns=fake-offer\r\n"),
    )?;
    io.wait_reply(&id).await?;
    loop {
        if let Message::Request { method, params, .. } = io.next_event().await? {
            assert_eq!(method, "item/tool/call");
            assert_eq!(params["threadId"], tid);
            assert_eq!(params["tool"], "echo_test");
            signal("RUST_TOOL_HELD", "drop")?;
            drop(supervisor);
            return Ok(());
        }
    }
}

fn signal(receipt: &str, expected: &str) -> Result {
    writeln!(std::io::stdout(), "{receipt}")?;
    std::io::stdout().flush()?;
    let mut signal = String::new();
    std::io::stdin().lock().read_line(&mut signal)?;
    assert_eq!(signal.trim_end(), expected);
    Ok(())
}

async fn failure(supervisor: &mut Supervisor, case: &str) -> Result<Value> {
    sign_in(supervisor).await?;
    let tid = start_thread(supervisor).await?;
    let io = supervisor.io()?;
    let id = io.begin_request(
        "thread/realtime/start",
        &RealtimeStart::new(&tid, "v=0\r\ns=fake-offer\r\n"),
    )?;
    io.wait_reply(&id).await?;
    if case.starts_with("responses-") {
        return failed_turn(supervisor, &tid).await;
    }
    let mut report = json!({"errors":[], "closed":null, "tools":[], "sdp":[]});
    loop {
        match io.next_event().await? {
            Message::Request { .. } => return Err("unexpected tool request after disconnect".into()),
            Message::Notification { method, params, .. } => match method.as_str() {
                "thread/realtime/error" => {
                    assert_eq!(params["threadId"], tid);
                    report["errors"]
                        .as_array_mut()
                        .ok_or("errors array")?
                        .push(params["message"].clone());
                    if case.starts_with("call-") {
                        let stop = io.begin_request("thread/realtime/stop", &ThreadId { thread_id: tid.clone() })?;
                        io.wait_reply(&stop).await?;
                    }
                }
                "thread/realtime/sdp" => {
                    report["sdp"]
                        .as_array_mut()
                        .ok_or("sdp array")?
                        .push(params["sdp"].clone());
                }
                "thread/realtime/closed" => {
                    assert_eq!(params["threadId"], tid);
                    report["closed"] = params["reason"].clone();
                    return Ok(report);
                }
                _ => {}
            },
            _ => return Err("unexpected response event".into()),
        }
    }
}

async fn failed_turn(supervisor: &mut Supervisor, tid: &str) -> Result<Value> {
    let io = supervisor.io()?;
    let mut report = json!({"errors":[], "closed":null, "tools":[]});
    loop {
        match io.next_event().await? {
            Message::Request { .. } => return Err("unexpected tool request after model refusal".into()),
            Message::Notification { method, params, .. } => match method.as_str() {
                "error" => {
                    assert_eq!(params["threadId"], tid);
                    report["errors"]
                        .as_array_mut()
                        .ok_or("errors array")?
                        .push(params["error"].clone());
                }
                "turn/completed" => {
                    assert_eq!(params["threadId"], tid);
                    assert_eq!(params["turn"]["status"], "failed");
                    report["status"] = params["turn"]["status"].clone();
                    let stop = io.begin_request("thread/realtime/stop", &ThreadId { thread_id: tid.into() })?;
                    io.wait_reply(&stop).await?;
                }
                "thread/realtime/closed" => {
                    assert_eq!(params["threadId"], tid);
                    report["closed"] = params["reason"].clone();
                    return Ok(report);
                }
                _ => {}
            },
            _ => return Err("unexpected response event".into()),
        }
    }
}

async fn sign_in(supervisor: &mut Supervisor) -> Result {
    let io = supervisor.io()?;
    let id = io.begin_request(
        "account/read",
        &AccountRead {
            refresh_token: Some(false),
        },
    )?;
    let before: AccountReadResult = serde_json::from_value(io.wait_reply(&id).await?)?;
    assert!(before.account.is_none());
    let id = io.begin_request(
        "account/login/start",
        &json!({"type":"apiKey","apiKey":"dummy-local-only"}),
    )?;
    let login: LoginResult = serde_json::from_value(io.wait_reply(&id).await?)?;
    assert!(matches!(login, LoginResult::ApiKey));
    let id = io.begin_request(
        "account/read",
        &AccountRead {
            refresh_token: Some(false),
        },
    )?;
    let raw = io.wait_reply(&id).await?;
    let after: AccountReadResult = serde_json::from_value(raw)?;
    assert!(matches!(after.account, Some(Account::ApiKey)));
    Ok(())
}

async fn start_thread(supervisor: &mut Supervisor) -> Result<String> {
    let io = supervisor.io()?;
    let settings = ThreadSettings::new(vec![DynamicTool {
        name: "echo_test".into(),
        description: "Synthetic echo".into(),
        input_schema: json!({"type":"object", "properties":{"message":{"type":"string"}},
            "required":["message"], "additionalProperties":false}),
    }]);
    let id = io.begin_request("thread/start", &settings)?;
    let thread: ThreadStartResult = serde_json::from_value(io.wait_reply(&id).await?)?;
    Ok(thread.thread.id)
}

async fn journey(supervisor: &mut Supervisor, case: &str) -> Result<Value> {
    sign_in(supervisor).await?;
    let tid = start_thread(supervisor).await?;
    let io = supervisor.io()?;
    let id = io.begin_request(
        "thread/realtime/start",
        &RealtimeStart::new(&tid, "v=0\r\ns=fake-offer\r\n"),
    )?;
    io.wait_reply(&id).await?;
    let mut report = json!({"sdp":[], "tools":[], "started":[], "closed":false, "transcripts":[]});
    delegation(supervisor, &tid, &mut report, case).await?;
    signal("RUST_TURN_COMPLETE", "append-observed")?;
    let io = supervisor.io()?;
    let id = io.begin_request("thread/realtime/stop", &ThreadId { thread_id: tid.clone() })?;
    io.wait_reply(&id).await?;
    loop {
        if let Message::Notification { method, params, .. } = io.next_event().await? {
            if method == "thread/realtime/closed" {
                assert_eq!(params["threadId"], tid);
                report["closed"] = json!(true);
                break;
            }
            assert_ne!(method, "thread/realtime/error");
        }
    }
    Ok(report)
}

async fn delegation(supervisor: &mut Supervisor, tid: &str, report: &mut Value, case: &str) -> Result {
    let io = supervisor.io()?;
    loop {
        match io.next_event().await? {
            Message::Request { id, method, params } => {
                assert_eq!(method, "item/tool/call");
                let tool: ToolCall = serde_json::from_value(params.clone())?;
                assert_eq!(tool.thread_id, tid);
                assert_eq!(tool.tool, "echo_test");
                assert_eq!(tool.arguments, json!({"message":"ping"}));
                report["tools"].as_array_mut().ok_or("tools array")?.push(params);
                report["turn_id"] = json!(tool.turn_id);
                if case == "survivor" {
                    signal("RUST_TOOL_HELD", "resume")?;
                }
                if case == "interrupt" {
                    let id = io.begin_request(
                        "turn/interrupt",
                        &TurnInterrupt {
                            thread_id: tid.into(),
                            turn_id: tool.turn_id,
                        },
                    )?;
                    io.wait_reply(&id).await?;
                    continue;
                }
                io.respond(
                    &id,
                    &ToolResult {
                        success: true,
                        content_items: vec![ToolContent::InputText { text: "echo-ok".into() }],
                    },
                )?;
            }
            Message::Notification { method, params, .. } => match method.as_str() {
                "thread/realtime/sdp"
                | "thread/realtime/started"
                | "thread/realtime/transcript/delta"
                | "thread/realtime/transcript/done" => {
                    record_notification(tid, &method, &params, report)?;
                }
                "thread/realtime/error" => return Err("unexpected realtime error".into()),
                "turn/completed" => {
                    verify_completed(tid, case, &params, report);
                    return Ok(());
                }
                _ => {}
            },
            _ => return Err("unexpected response event".into()),
        }
    }
}

fn verify_completed(tid: &str, case: &str, params: &Value, report: &Value) {
    assert_eq!(params["threadId"], tid);
    assert_eq!(
        params["turn"]["status"],
        if case == "interrupt" {
            "interrupted"
        } else {
            "completed"
        }
    );
    assert_eq!(params["turn"]["id"], report["turn_id"]);
}

fn record_notification(tid: &str, method: &str, params: &Value, report: &mut Value) -> Result {
    assert_eq!(params["threadId"], tid);
    let (key, value) = match method {
        "thread/realtime/sdp" => ("sdp", params["sdp"].clone()),
        "thread/realtime/started" => ("started", params["version"].clone()),
        _ => (
            "transcripts",
            json!({"method":method, "role":params["role"],
            "delta":params.get("delta"), "text":params.get("text")}),
        ),
    };
    report[key].as_array_mut().ok_or("report array")?.push(value);
    Ok(())
}
