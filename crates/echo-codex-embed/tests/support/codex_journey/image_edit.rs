//! Eligible `ChatGPT` thread and native image edit through the embedded pin.
use super::*;
use std::{os::unix::fs::OpenOptionsExt, path::Path};

pub(super) fn seed_auth(home: &Path, auth: &Value) -> Result {
    let file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(home.join("auth.json"))?;
    serde_json::to_writer(file, auth)?;
    Ok(())
}

pub(super) fn selected(case: &str) -> bool {
    matches!(
        case,
        "thread_tools_include_image_gen" | "edit_uses_last_snapshot_image_without_paths"
    )
}

pub(super) async fn journey(supervisor: &mut Supervisor, home: &Path, config: &Value) -> Result<Value> {
    let io = supervisor.io()?;
    let id = io.begin_request("account/read", &json!({"refreshToken":false}))?;
    assert_eq!(io.wait_reply(&id).await?["account"]["type"], "chatgpt");
    let id = io.begin_request("thread/start", &settings()?)?;
    let started: ThreadStartResult = serde_json::from_value(io.wait_reply(&id).await?)?;
    let thread = started.thread.id;
    let id = io.begin_request(
        "thread/realtime/start",
        &RealtimeStart::new(&thread, "v=0\r\ns=fake-offer\r\n"),
    )?;
    io.wait_reply(&id).await?;
    let completion = observe_turn(io, &thread, home, config).await?;
    signal("RUST_TURN_COMPLETE", "append-observed")?;
    let id = io.begin_request("thread/realtime/stop", &ThreadId { thread_id: thread })?;
    io.wait_reply(&id).await?;
    Ok(completion)
}

async fn observe_turn(
    io: &mut echo_codex::codex_supervisor::LocalIo,
    thread: &str,
    home: &Path,
    config: &Value,
) -> Result<Value> {
    let mut turn = None;
    let mut completion = None;
    loop {
        match io.next_event().await? {
            Message::Notification { method, params, .. } if method == "turn/started" => {
                assert_eq!(params["threadId"], thread);
                turn = Some(
                    params["turn"]["id"]
                        .as_str()
                        .ok_or("missing realtime turn id")?
                        .to_owned(),
                );
            }
            Message::Request { id, method, params } => {
                assert_eq!(method, "item/tool/call");
                let call: ToolCall = serde_json::from_value(params)?;
                assert_eq!(
                    (call.thread_id.as_str(), call.turn_id.as_str(), call.tool.as_str()),
                    (
                        thread,
                        turn.as_deref().ok_or("missing realtime turn id")?,
                        "fixture_snapshot"
                    )
                );
                let image_url = config["jpeg"].as_str().ok_or("missing JPEG fixture")?.into();
                io.respond(
                    &id,
                    &ToolResult {
                        success: true,
                        content_items: vec![ToolContent::InputImage { image_url }],
                    },
                )?;
            }
            Message::Notification { method, params, .. }
                if method == "item/completed" && params["item"]["type"] == "imageGeneration" =>
            {
                assert!(
                    completion
                        .replace(read_completion(&params, thread, turn.as_deref(), home)?)
                        .is_none()
                );
            }
            Message::Notification { method, params, .. } if method == "turn/completed" => {
                assert_eq!(params["threadId"], thread);
                assert_eq!(params["turn"]["id"].as_str(), turn.as_deref());
                assert_eq!(params["turn"]["status"], "completed");
                return Ok(json!({"image":completion}));
            }
            Message::Notification { method, .. } if method == "error" => return Err("runner error".into()),
            _ => {}
        }
    }
}

fn read_completion(params: &Value, thread: &str, turn: Option<&str>, home: &Path) -> Result<Value> {
    assert_eq!(params["threadId"], thread);
    assert_eq!(params["turnId"].as_str(), turn);
    assert_eq!(params["item"]["status"], "completed");
    let path = Path::new(params["item"]["savedPath"].as_str().ok_or("no generated PNG")?);
    let relative = path.strip_prefix(home)?;
    let bytes = std::fs::read(path)?;
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    Ok(json!({"path":relative,"bytes":bytes}))
}

fn settings() -> Result<Value> {
    let mut settings = serde_json::to_value(ThreadSettings::new(vec![DynamicTool {
        name: "fixture_snapshot".into(),
        description: "Return the synthetic snapshot".into(),
        input_schema: json!({"type":"object","properties":{},"additionalProperties":false}),
    }]))?;
    settings["model"] = "gpt-6.1-sol".into();
    settings["config"]["features.code_mode.direct_only_tool_namespaces"] = json!(["web", "functions", "image_gen"]);
    assert_eq!(settings["environments"], json!([]));
    for flag in ["shell_tool", "unified_exec", "view_image"] {
        assert_eq!(settings["config"][format!("features.{flag}")], false);
    }
    Ok(settings)
}
