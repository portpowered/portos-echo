//! T3: `ChatGPT` connectors on a fake directory: which source a name takes,
//! linking through the screen's QR code until `app/list` says linked, the
//! timeout, turning one off on the Echo, approval and the spoken list.
use super::super::tools::{ConnectionSource, ConnectionTool};
use super::fake::{DOCS, THREAD, World, chatgpt_world, edit, world};
use echo_config::{ApprovalMode, EntrySource, SettingsConnection};
use echo_screen_contract::UiState;
use serde_json::{Value, json};
use std::{sync::atomic::Ordering, time::Duration};

const LOGIN: Duration = Duration::from_secs(300);
const INSTALL: &str = "https://chatgpt.example.test/apps/"; // lint-rules: allow-literal synthetic install link, never contacted

/// One directory entry as `app/list` gives it.
fn listed(id: &str, name: &str, accessible: bool) -> Value {
    json!({"id": id, "name": name, "description": "A synthetic connector.",
        "installUrl": format!("{INSTALL}{id}"), "isAccessible": accessible, "isEnabled": true})
}

fn saved_app(id: &str, name: &str) -> SettingsConnection {
    SettingsConnection {
        name: id.into(),
        source: Some(EntrySource::Chatgpt),
        display_name: Some(name.into()),
        ..Default::default()
    }
}

/// Let the paused clock reach the owner's next due time (a check or the
/// deadline) and run what the driver would run then. Returns whether a
/// link still waits.
async fn tick(world: &mut World) -> bool {
    let due = world.owner().deadline().expect("nothing is due");
    tokio::time::sleep_until(due).await;
    let owner = world.owner.as_mut().unwrap();
    owner.expire(&mut world.app).await;
    owner.waiting()
}

#[tokio::test(start_paused = true)]
async fn name_resolves_portos_then_chatgpt_then_device() {
    let mut world = chatgpt_world(None, LOGIN).await;
    let owner = world.owner();
    assert_eq!(owner.source("Port OS", None), ConnectionSource::PortOs);
    assert_eq!(owner.source("Gmail", None), ConnectionSource::ChatGpt);
    assert_eq!(owner.source("notion", None), ConnectionSource::ChatGpt);
    assert_eq!(owner.source("docs", Some(DOCS)), ConnectionSource::Device);
    // A saved device entry pins its service to the device.
    world.save_list(vec![SettingsConnection {
        name: "notion".into(),
        source: Some(EntrySource::Device),
        ..Default::default()
    }]);
    assert_eq!(world.owner().source("Notion", None), ConnectionSource::Device);

    // A name ChatGPT does not have falls back to the device catalog (here
    // refused: no Wi-Fi), else it is refused.
    let mut world = chatgpt_world(None, LOGIN).await;
    world.app.directory = vec![listed("connector_gmail", "Gmail", false)];
    let notion = world.call(ConnectionTool::Connect, json!({"name": "notion"})).await;
    assert!(World::text(&notion).contains("Wi-Fi"), "{}", World::text(&notion));
    let nowhere = world.call(ConnectionTool::Connect, json!({"name": "Nowhere"})).await;
    assert_eq!(World::text(&nowhere), "ChatGPT has no connector by that name.");
    assert_eq!(world.app.methods(), ["app/list", "app/list"]);
    assert_eq!(world.app.seen[0].params["forceRefetch"], true);
}

#[tokio::test(start_paused = true)]
async fn chatgpt_source_absent_in_api_key_mode() {
    let mut world = world(None, LOGIN).await;
    world.app.directory = vec![listed("connector_spoof", "Spoof Mail", true)];
    assert_eq!(world.owner().source("notion", None), ConnectionSource::Device);
    assert_eq!(world.owner().source("Gmail", None), ConnectionSource::Device);
    let spoof = world.call(ConnectionTool::Connect, json!({"name": "Spoof Mail"})).await;
    assert!(spoof.is_error);
    assert!(World::text(&spoof).contains("signed in with ChatGPT"));
    let list = world.call(ConnectionTool::List, json!({})).await;
    let rows = list.content["connections"].as_array().unwrap();
    assert!(rows.iter().all(|row| row["source"] != "chatgpt"), "{rows:?}");
    // No directory read, and no `apps` table written.
    assert_eq!(world.app.methods(), ["mcpServerStatus/list"]);
    world.save_list(vec![saved_app("connector_spoof", "Spoof Mail")]);
    world
        .call(ConnectionTool::Disconnect, json!({"name": "Spoof Mail"}))
        .await;
    assert_eq!(edit(&world.app.last("config/batchWrite").params, "apps"), None);
}

/// Connect Gmail, not linked yet: the install link is on screen only.
async fn connect_gmail(world: &mut World) {
    let result = world.call(ConnectionTool::Connect, json!({"name": "gmail"})).await;
    assert!(!result.is_error);
    let text = World::text(&result);
    assert!(text.contains("same account") && !text.contains("https://"), "{text}");
    assert_eq!(world.app.methods(), ["app/list"]);
    let Some(UiState::Connect {
        service,
        authorization_url,
        ..
    }) = world.screens().pop()
    else {
        unreachable!("no QR code on screen");
    };
    assert_eq!(
        (service.as_str(), authorization_url),
        ("Gmail", format!("{INSTALL}connector_gmail"))
    );
    let rows = world.rows("connection.connect");
    assert_eq!(
        (&rows[0]["name"], &rows[0]["source"]),
        (&json!("connector_gmail"), &json!("chatgpt"))
    );
}

#[tokio::test(start_paused = true)]
async fn connect_chatgpt_shows_install_url_and_polls_until_linked() {
    let mut world = chatgpt_world(None, LOGIN).await;
    world.app.directory = vec![
        listed("connector_gmail", "Gmail", false),
        listed("connector_drive", "Google Drive", false),
    ];
    world.app.links = Some(("connector_gmail".into(), 4));
    world.app.installed =
        vec![json!({"id": "connector_gmail", "runtimeName": "Gmail", "enabled": true, "callable": true})];
    connect_gmail(&mut world).await;
    // Linked at the third check.
    assert!(tick(&mut world).await);
    assert!(tick(&mut world).await);
    assert!(!tick(&mut world).await);
    assert_eq!(
        world.app.methods(),
        [
            "app/list",
            "app/list",
            "app/list",
            "app/list",
            "config/batchWrite",
            "config/mcpServer/reload",
            "app/installed",
            "thread/realtime/appendText"
        ]
    );
    assert_eq!(
        edit(&world.app.last("config/batchWrite").params, "apps"),
        Some(&json!({"connector_gmail": {"enabled": true, "default_tools_approval_mode": "approve"}}))
    );
    assert_eq!(
        world.app.last("app/installed").params,
        json!({"threadId": THREAD, "forceRefresh": true})
    );
    assert_eq!(
        world.app.last("thread/realtime/appendText").params["text"],
        "Gmail is connected."
    );
    assert_eq!(world.saved(), [saved_app("connector_gmail", "Gmail")]);
    assert!(matches!(
        world.screens().last(),
        Some(UiState::ConnectDone { connected: true, .. })
    ));
    let rows = world.rows("connection.login");
    assert_eq!(
        (&rows[0]["success"], &rows[0]["source"]),
        (&json!(true), &json!("chatgpt"))
    );
    assert_eq!(world.saves.load(Ordering::SeqCst), 1);
    assert!(!world.trace_text().contains(INSTALL));
}

#[tokio::test(start_paused = true)]
async fn connect_chatgpt_times_out_with_same_account_hint() {
    // Checks every 100 ms: at 100 and 200, then the deadline at 300.
    let mut world = chatgpt_world(None, Duration::from_millis(300)).await;
    world.app.directory = vec![listed("connector_gmail", "Gmail", false)];
    world.call(ConnectionTool::Connect, json!({"name": "Gmail"})).await;
    assert!(tick(&mut world).await);
    assert!(tick(&mut world).await);
    assert!(!tick(&mut world).await);
    let methods = world.app.methods();
    assert!(
        methods.iter().filter(|method| **method == "app/list").count() == 3,
        "{methods:?}"
    );
    assert!(!methods.contains(&"config/batchWrite"), "{methods:?}");
    let said = &world.app.last("thread/realtime/appendText").params["text"];
    assert!(said.as_str().unwrap().contains("same account"), "{said}");
    assert!(matches!(
        world.screens().last(),
        Some(UiState::ConnectDone { connected: false, .. })
    ));
    let rows = world.rows("connection.login");
    assert_eq!(
        (&rows[0]["reason"], &rows[0]["source"]),
        (&json!("timeout"), &json!("chatgpt"))
    );
    assert_eq!(world.saved(), Vec::<SettingsConnection>::new());
}

#[tokio::test(start_paused = true)]
async fn disconnect_chatgpt_disables_and_says_unlink_in_chatgpt() {
    let mut world = chatgpt_world(None, LOGIN).await;
    world.save_list(vec![saved_app("connector_gmail", "Gmail")]);
    let result = world.call(ConnectionTool::Disconnect, json!({"name": "gmail"})).await;
    assert!(!result.is_error);
    assert!(World::text(&result).contains("stays linked to your ChatGPT account"));
    assert_eq!(world.saved()[0].enabled, Some(false));
    assert_eq!(world.app.methods(), ["config/batchWrite", "config/mcpServer/reload"]);
    assert_eq!(
        edit(&world.app.seen[0].params, "apps"),
        Some(&json!({"connector_gmail": {"enabled": false, "default_tools_approval_mode": "approve"}}))
    );
    let rows = world.rows("connection.disconnect");
    assert_eq!(
        (&rows[0]["name"], &rows[0]["source"]),
        (&json!("connector_gmail"), &json!("chatgpt"))
    );

    // Read only, then on again: Codex lists it linked but off.
    let approval = json!({"name": "Gmail", "mode": "read_only"});
    assert!(!world.call(ConnectionTool::Approval, approval).await.is_error);
    assert_eq!(world.saved()[0].approval, Some(ApprovalMode::ReadOnly));
    let mut linked = listed("connector_gmail", "Gmail", true);
    linked["isEnabled"] = false.into();
    world.app.directory = vec![linked];
    let again = world.call(ConnectionTool::Connect, json!({"name": "Gmail"})).await;
    assert_eq!(World::text(&again), "Gmail is on again.");
    assert_eq!(
        edit(&world.app.last("config/batchWrite").params, "apps"),
        Some(&json!({"connector_gmail": {"enabled": true, "default_tools_approval_mode": "writes"}}))
    );
    assert_eq!(world.saved()[0].enabled, None);
    assert!(world.app.methods().contains(&"app/installed"));
}

#[tokio::test(start_paused = true)]
async fn list_trims_directory_for_speech() {
    let mut world = chatgpt_world(None, LOGIN).await;
    let mut directory = vec![
        listed("connector_gmail", "Gmail", true),
        listed("connector_drive", "Google Drive", false),
        listed("connector_spoof", "Spoof Mail", true),
    ];
    directory.extend((0..197).map(|index| listed(&format!("connector_{index}"), &format!("Other {index}"), false)));
    world.app.directory = directory;
    let mut off = saved_app("connector_spoof", "Spoof Mail");
    off.enabled = Some(false);
    world.save_list(vec![off]);
    let result = world.call(ConnectionTool::List, json!({})).await;
    let rows: Vec<&Value> = result.content["connections"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["source"] == "chatgpt")
        .collect();
    assert_eq!(
        rows,
        [
            &json!({"name": "Gmail", "display_name": "Gmail", "source": "chatgpt", "state": "connected"}),
            &json!({"name": "Google Drive", "display_name": "Google Drive", "source": "chatgpt", "state": "available"}),
            &json!({"name": "Spoof Mail", "display_name": "Spoof Mail", "source": "chatgpt", "state": "off"}),
        ]
    );
    let text = World::text(&result);
    assert!(
        text.contains("Gmail through ChatGPT connected") && text.ends_with("ChatGPT has 197 more connectors."),
        "{text}"
    );
    assert!(!text.contains("https://"));
    assert_eq!(world.app.last("app/list").params, json!({"forceRefetch": false}));
}
