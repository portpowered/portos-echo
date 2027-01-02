//! T1. Real Settings persistence, a fake gateway command and a paused clock.
use super::*;
use crate::bridge_endpoint::{ScreenCommands, SettingsCompletion, SettingsService};
use crate::bridge_settings::settings_restart;
use echo_config::{BridgeConfig, SettingsOverlay};
use echo_contracts::endpoint::CAPABILITY_PREFIX;
use echo_screen_contract::settings_v1::PromptTextsV1;
use serde_json::json;
use std::{fs, path::Path, time::Duration};

fn host(home: &Path, enabled: bool) -> SettingsHost {
    local_host(home, enabled, false)
}

fn local_host(home: &Path, enabled: bool, vision_stream: bool) -> SettingsHost {
    let text = format!(
        "[echo]\nhost='127.0.0.1'\n[live]\nvoice='cove'\ncredential_file='absent/live'\n[agent]\n[mcp]\n[screen]\npairing_token_file='absent/pairing'\n[audit]\nlog_dir='absent/logs'\n[home]\ndir='{}'\n",
        home.display()
    );
    let mut base = BridgeConfig::from_toml_str(&text).unwrap();
    base.portos_endpoint.remote_configuration = enabled;
    base.vision.stream = vision_stream;
    let prompts = PromptTextsV1 {
        voice: echo_config::LIVE_INSTRUCTIONS.into(),
        runner: echo_config::RUNNER_INSTRUCTIONS.into(),
    };
    SettingsHost::open(base, SettingsOverlay::default(), prompts, Vec::new()).unwrap()
}

async fn serve(root: &Path, exercise: impl AsyncFnOnce(&Port)) -> SettingsCompletion {
    let host = host(&root.join("home"), true);
    let (send, requests) = channel(&host.effective().portos_endpoint);
    let port = send.unwrap();
    let (owner, _screen) = SettingsService::resume(Box::new(host));
    let owner = owner.with_trace(Trace::open(&root.join("trace"), "chatgpt").unwrap());
    Box::pin(owner.serve_inbox(exercise(&port), || LinkStatusV1::Linked, &|| None, None, requests))
        .await
        .1
}

fn command(interface: &str, name: &str, body: Value) -> (watch::Sender<()>, Command) {
    let header = serde_json::from_value(json!({
        "namespace": format!("{CAPABILITY_PREFIX}{interface}"), "name": name, "version":"1.0", "id":"request-1",
    }))
    .unwrap();
    let (serving, lease) = watch::channel(());
    let received = Instant::now();
    let deadline = received + Duration::from_secs(10);
    (
        serving,
        Command {
            header,
            body,
            route: "synthetic-device".into(),
            received,
            deadline,
            lease,
        },
    )
}

async fn send(port: &Port, operation: &str, body: Value) -> (Reply, Option<AfterReply>) {
    let (_serving, command) = command(config::INTERFACE, operation, body);
    let name = name(&command.header).unwrap();
    let (report, after) = port.reply(command, name, None).await;
    assert_eq!(report.request_id.as_deref(), Some("request-1"));
    (report.reply.unwrap(), after)
}

async fn instructions(port: &Port, operation: &str, body: Value) -> Instructions {
    let (reply, after) = send(port, operation, body).await;
    assert!(after.is_none());
    let Reply::Instructions(snapshot) = reply else {
        unreachable!("unexpected instructions reply: {}", reply.code());
    };
    *snapshot
}

async fn get_configuration(port: &Port) -> Configuration {
    let (reply, after) = send(port, config::GET_CONFIGURATION, json!({})).await;
    assert!(after.is_none());
    let Reply::Configuration(snapshot) = reply else {
        unreachable!("unexpected configuration reply: {}", reply.code());
    };
    *snapshot
}

#[tokio::test(start_paused = true)]
async fn only_a_live_opted_in_settings_owner_declares_the_interface_without_config() {
    let root = tempfile::tempdir().unwrap();
    let off = host(root.path(), false);
    assert!(channel(&off.effective().portos_endpoint).0.is_none());
    let on = host(root.path(), true);
    let (port, requests) = channel(&on.effective().portos_endpoint);
    let port = port.unwrap();
    let screen = ScreenCommands::default();
    let mut with_settings = commands::capabilities(&screen, Some(&port)).await;
    assert_eq!(with_settings.pop(), port.interface());
    assert_eq!(with_settings, commands::capabilities(&screen, None).await);
    assert_eq!(
        serde_json::to_value(port.interface()).unwrap(),
        json!({
            "name": format!("{CAPABILITY_PREFIX}assistant-configuration"), "version": "1.0"
        })
    );
    assert_eq!(
        name(
            &command("assistant-session", config::SET_INSTRUCTIONS, json!({}))
                .1
                .header
        ),
        None
    );
    assert_eq!(name(&command(config::INTERFACE, "other", json!({})).1.header), None);
    drop(requests);
    assert!(port.interface().is_none());
    assert_eq!(with_settings, commands::capabilities(&screen, Some(&port)).await);
    assert_eq!(
        send(&port, config::GET_CONFIGURATION, json!({})).await.0.code(),
        UNAVAILABLE
    );
}

#[tokio::test(start_paused = true)]
async fn edits_and_reset_apply_only_to_the_requested_prompt_without_restart_or_trace_content() {
    let root = tempfile::tempdir().unwrap();
    let done = serve(root.path(), async |port| {
        for (target, default) in [("voice", echo_config::LIVE_INSTRUCTIONS), ("runner", echo_config::RUNNER_INSTRUCTIONS)] {
            let original = instructions(port, config::GET_INSTRUCTIONS, json!({"target": target})).await;
            assert_eq!(original.text, default);
            let edit = json!({"target": target, "expectedRevision": original.revision, "text":"Sensitive synthetic prompt.\n"});
            let saved = instructions(port, config::SET_INSTRUCTIONS, edit.clone()).await;
            assert_eq!(saved.text, "Sensitive synthetic prompt.\n");
            assert_eq!(saved.target.as_str(), target);
            assert_ne!(saved.revision, original.revision);
            assert_eq!(send(port, config::SET_INSTRUCTIONS, edit).await.0.code(), STALE);
            let reset = json!({"target": target, "expectedRevision": saved.revision});
            assert_eq!(instructions(port, config::RESET_INSTRUCTIONS, reset).await, original);
        }
    }).await;
    assert!(!done.restart_requested);
    assert_eq!(done.host.prompts().voice, echo_config::LIVE_INSTRUCTIONS);
    assert_eq!(done.host.prompts().runner, echo_config::RUNNER_INSTRUCTIONS);
    let trace = fs::read_to_string(root.path().join("trace")).unwrap();
    assert!(trace.contains("prompt.saved"));
    assert!(!trace.contains("Sensitive synthetic prompt"));
}

#[test]
fn revisions_observe_both_screen_writes_and_prompt_tool_writes() {
    let root = tempfile::tempdir().unwrap();
    let mut host = host(root.path(), true);
    let mut edit = Edit {
        host: &mut host,
        restart: &Restart::default(),
        trace: None,
        link: LinkStatusV1::Linked,
    };
    let latest = |edit: &mut Edit<'_>| {
        let reply = edit.instructions(Target::Voice, None).unwrap();
        let Reply::Instructions(current) = reply else {
            unreachable!("missing instructions")
        };
        current
    };
    let first = latest(&mut edit);
    let prompt = PromptSaveV1 {
        version: SettingsVersionV1,
        text: "screen".into(),
    };
    let screen = SettingsOperation::Prompt(PromptKind::Voice, prompt);
    assert!(matches!(
        edit.host.transaction(screen, LinkStatusV1::Linked),
        SettingsReply::Saved(_)
    ));
    assert_eq!(
        edit.instructions(Target::Voice, Some((first.revision, "lost".into()))),
        Err(STALE)
    );
    let second = latest(&mut edit);
    assert_eq!(second.text, "screen");
    prompts::write_base(root.path(), "voice", "tool").unwrap();
    assert_eq!(
        edit.instructions(Target::Voice, Some((second.revision, "lost".into()))),
        Err(STALE)
    );
    assert_eq!(latest(&mut edit).text, "tool");
}

#[tokio::test(start_paused = true)]
async fn runtime_edit_is_sparse_durable_and_waits_for_ack_before_idle_restart() {
    let root = tempfile::tempdir().unwrap();
    let done = serve(root.path(), async |port| {
        let before = get_configuration(port).await;
        assert!(!before.restart_pending);
        let changes = json!({
            "protocol": "realtime", "realtimeModel": "gpt-realtime-2.1", "realtimeVoice": "cedar",
            "realtimeEffort": "low", "delegateModel": "synthetic-model", "delegateEffort": "medium",
            "delegateSpeed": "standard", "webSearch":"disabled"
        });
        let update = json!({"expectedRevision":before.revision,"changes":changes});
        let (reply, after) = send(port, config::UPDATE_CONFIGURATION, update.clone()).await;
        let Reply::Configuration(saved) = reply else {
            unreachable!("runtime edit failed: {}", reply.code())
        };
        assert_eq!(serde_json::to_value(&saved.runtime).unwrap(), changes);
        assert_ne!(saved.revision, before.revision);
        assert!(saved.restart_pending);
        assert_eq!(get_configuration(port).await, *saved);
        assert_eq!(send(port, config::UPDATE_CONFIGURATION, update).await.0.code(), STALE);
        assert!(!settings_restart::replacement_pending());
        drop(after);
        assert!(settings_restart::replacement_pending());
    })
    .await;
    assert!(done.restart_requested);
    let settings = fs::read_to_string(root.path().join("home/settings.toml")).unwrap();
    assert!(settings.contains("synthetic-model"));
    let base = host(&root.path().join("restart"), true);
    let restored = SettingsOverlay::from_toml_str(&settings)
        .unwrap()
        .apply_to(base.effective())
        .unwrap();
    assert_eq!(restored.live, done.host.effective().live);
    assert_eq!(restored.codex, done.host.effective().codex);
    for unrelated in ["credential", "camera", "vision", "portos", "agent_tools"] {
        assert!(!settings.contains(unrelated));
    }
}

#[tokio::test(start_paused = true)]
async fn simultaneous_writers_get_one_success_and_one_stale_reply_and_no_text_in_audit() {
    let root = tempfile::tempdir().unwrap();
    let audit = Trace::open(&root.path().join("commands"), "chatgpt").unwrap();
    let done = serve(root.path(), async |port| {
        let original = instructions(port, config::GET_INSTRUCTIONS, json!({"target":"runner"})).await;
        let write = |text| {
            command(
                config::INTERFACE,
                config::SET_INSTRUCTIONS,
                json!({
                    "expectedRevision":original.revision, "target":"runner", "text":text,
                }),
            )
        };
        let (_first, first) = write("private-first");
        let (_second, mut second) = write("private-second");
        second.header.id = "request-2".into();
        let ((first, _), (second, _)) = tokio::join!(
            biased;
            port.reply(first, config::SET_INSTRUCTIONS, Some(&audit)),
            port.reply(second, config::SET_INSTRUCTIONS, Some(&audit)),
        );
        assert_eq!(first.request_id.as_deref(), Some("request-1"));
        assert_eq!(second.request_id.as_deref(), Some("request-2"));
        assert_eq!(first.reply.unwrap().code(), "OK");
        assert_eq!(second.reply.unwrap().code(), STALE);
    })
    .await;
    assert_eq!(done.host.prompts().runner, "private-first");
    assert_eq!(done.host.prompts().voice, echo_config::LIVE_INSTRUCTIONS);
    assert_eq!(
        prompts::read_base(&root.path().join("home"), "runner").unwrap(),
        "private-first"
    );
    let trace = fs::read_to_string(root.path().join("commands")).unwrap();
    assert_eq!(trace.matches("endpoint.command").count(), 2);
    assert!(trace.contains(STALE));
    assert!(!trace.contains("private-"));
}

#[tokio::test(start_paused = true)]
async fn malformed_requests_and_unrelated_fields_do_not_write_or_schedule_restart() {
    let root = tempfile::tempdir().unwrap();
    let done = serve(root.path(), async |port| {
        let before = get_configuration(port).await;
        for changes in [
            json!({}),
            json!([]),
            json!({"realtimeVoice":null}),
            json!({"realtimeEffort":"unsupported"}),
            json!({"protocol":"other"}),
            json!({"delegateModel":"bad\nvalue"}),
            json!({"delegateEffort":"huge"}),
            json!({"visionStream":true}),
            json!({"camera":{}}),
            json!({"apiKey":"synthetic"}),
            json!({"portos":{"allowTools":[]}}),
            json!({"home":{"agentTools":[]}}),
            json!({"remoteConfiguration":false}),
        ] {
            let update = json!({"expectedRevision":before.revision,"changes":changes});
            let (reply, after) = send(port, config::UPDATE_CONFIGURATION, update).await;
            assert_eq!(reply.code(), INVALID, "changes {changes}");
            assert!(after.is_none());
        }
        assert_eq!(get_configuration(port).await, before);
        let target = json!({"target":"voice"});
        let original = instructions(port, config::GET_INSTRUCTIONS, target).await;
        for text in [" ".into(), "a".repeat(32_769)] {
            let request = json!({"target":"voice","text":text,"expectedRevision":original.revision});
            assert_eq!(send(port, config::SET_INSTRUCTIONS, request).await.0.code(), INVALID);
        }
        let request = json!({"target":"unknown"});
        assert_eq!(send(port, config::GET_INSTRUCTIONS, request).await.0.code(), INVALID);
        let missing = json!({"target":"voice", "expectedRevision":""});
        assert_eq!(send(port, config::RESET_INSTRUCTIONS, missing).await.0.code(), INVALID);
        assert_eq!(send(port, config::GET_CONFIGURATION, json!([])).await.0.code(), INVALID);
    })
    .await;
    assert!(!done.restart_requested);
    assert!(!root.path().join("home/settings.toml").exists());
    assert!(!root.path().join("home/prompts/voice.md").exists());
}

#[test]
fn protocol_changes_cannot_enable_a_dormant_camera_stream() {
    let root = tempfile::tempdir().unwrap();
    let mut host = local_host(root.path(), true, true);
    let before = configuration(&host).unwrap();
    assert_eq!(before.runtime.protocol, "live");
    let mut edit = Edit {
        host: &mut host,
        restart: &Restart::default(),
        trace: None,
        link: LinkStatusV1::Linked,
    };
    let change = json!({"expectedRevision":before.revision,"changes":{"protocol":"realtime"}});
    assert_eq!(edit.execute(config::UPDATE_CONFIGURATION, change), Err(INVALID));
    assert_eq!(configuration(&host).unwrap(), before);
    assert!(!root.path().join("settings.toml").exists());
}

#[tokio::test(start_paused = true)]
async fn no_op_does_not_restart_and_sparse_patch_preserves_all_other_fields() {
    let root = tempfile::tempdir().unwrap();
    let done = serve(root.path(), async |port| {
        let mut expected = get_configuration(port).await;
        let change = json!({"expectedRevision":expected.revision,"changes":{"protocol":expected.runtime.protocol}});
        let (reply, after) = send(port, config::UPDATE_CONFIGURATION, change).await;
        assert_eq!(reply, Reply::Configuration(Box::new(expected.clone())));
        assert!(after.is_none());
        let change = json!({"expectedRevision":expected.revision,"changes":{"webSearch":"cached"}});
        let (reply, after) = send(port, config::UPDATE_CONFIGURATION, change).await;
        expected.runtime.web_search = "cached".into();
        let Reply::Configuration(snapshot) = reply else {
            unreachable!("sparse edit failed")
        };
        assert_eq!(snapshot.runtime, expected.runtime);
        assert!(after.is_some());
    })
    .await;
    assert!(done.restart_requested);
}

#[tokio::test(start_paused = true)]
async fn disconnected_expired_cancelled_or_disabled_requests_never_commit() {
    let root = tempfile::tempdir().unwrap();
    for case in ["lease", "expired", "cancelled", "opt_out", "unlinked"] {
        let mut host = host(root.path(), case != "opt_out");
        let (serving, lease) = watch::channel(());
        let (answer, receive) = oneshot::channel();
        let deadline = Instant::now() + Duration::from_secs(u64::from(case != "expired"));
        let body = json!({
            "target":"runner","text":"cancelled", "expectedRevision":fingerprint("runner", echo_config::RUNNER_INSTRUCTIONS.as_bytes())
        });
        let request = Request {
            name: config::SET_INSTRUCTIONS,
            body,
            lease,
            deadline,
            answer,
        };
        if case == "lease" {
            serving.send_replace(());
        }
        if case == "cancelled" {
            drop(receive);
        }
        let link = if case == "unlinked" {
            LinkStatusV1::LinkRequired
        } else {
            LinkStatusV1::Linked
        };
        request.commit(&mut host, &Restart::default(), None, link);
        assert_eq!(host.prompts().runner, echo_config::RUNNER_INSTRUCTIONS);
        assert!(!root.path().join("prompts/runner.md").exists());
    }
}
