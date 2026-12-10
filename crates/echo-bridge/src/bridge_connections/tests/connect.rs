//! T3: `connect_service` on a fake app server, with the real callback front on
//! a free port and a fake Codex listener for cancellations.
use super::super::tools::ConnectionTool;
use super::fake::{DOCS, STATE, World, denial, edit, login_url, port_open, world};
use crate::bridge_mcp::bridge_presentation::Face;
use echo_config::SettingsConnection;
use echo_screen_contract::UiState;
use serde_json::json;
use std::{sync::atomic::Ordering, time::Duration};

const LOGIN: Duration = Duration::from_secs(300);
const ADDRESS: &str = "echo.test";

/// The QR code on screen now, as (attempt id, service, URL, expiry).
fn shown_qr(world: &mut World) -> (String, String, String, u64) {
    let screens = world.screens();
    let Some(UiState::Connect {
        attempt_id,
        service,
        authorization_url,
        expires_at_unix,
        ..
    }) = screens.last()
    else {
        unreachable!("no QR code on screen");
    };
    (
        attempt_id.clone(),
        service.clone(),
        authorization_url.clone(),
        *expires_at_unix,
    )
}

fn shown_done(world: &mut World) -> (String, bool) {
    let screens = world.screens();
    let Some(UiState::ConnectDone { service, connected, .. }) = screens.last() else {
        unreachable!("no connect outcome on screen");
    };
    (service.clone(), *connected)
}

async fn connect(world: &mut World, args: serde_json::Value) -> echo_agent_api::ToolResult {
    world.call(ConnectionTool::Connect, args).await
}

#[tokio::test]
async fn connect_writes_config_opens_front_and_shows_qr() {
    let mut world = world(Some(ADDRESS), LOGIN).await;
    let result = connect(&mut world, json!({"name": "Notion"})).await;
    assert!(!result.is_error);
    let text = World::text(&result);
    assert!(text.contains("QR code for Notion"), "{text}");
    assert!(!text.contains("auth.example.test") && !text.contains(STATE));
    let methods = ["config/batchWrite", "config/mcpServer/reload", "mcpServer/oauth/login"];
    assert_eq!(world.app.methods(), methods);
    // The overlay is written before the app server's config.
    let write = &world.app.seen[0];
    assert!(write.overlay.contains("notion"));
    let callback = format!("https://{ADDRESS}:{}/callback", world.phone_port); // lint-rules: allow-literal synthetic callback address, never contacted
    assert_eq!(edit(&write.params, "mcp_oauth_callback_url"), Some(&json!(callback)));
    assert!(edit(&write.params, "mcp_servers").unwrap().get("notion").is_some());
    // The front opens after the reload and before the login.
    assert!(!world.app.seen[1].phone_open);
    let login = world.app.last("mcpServer/oauth/login");
    assert!(login.phone_open);
    assert_eq!(login.params["name"], "notion");
    assert_eq!(world.app.logins, [Some("notion".to_owned())]);
    let (_, service, url, _) = shown_qr(&mut world);
    assert_eq!((service.as_str(), url), ("Notion", login_url()));
    assert!(world.owner().waiting());
    // The QR code covers the face, so the caption strip clears.
    assert_eq!(*world.presentation.faces().borrow(), Face::Hidden);
    let rows = world.rows("connection.connect");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (&rows[0]["name"], &rows[0]["source"]),
        (&json!("notion"), &json!("device"))
    );
    assert!(!world.trace_text().contains("auth.example.test"));
    assert!(!world.trace_text().contains(STATE));
}

#[tokio::test]
async fn connecting_the_same_server_twice_keeps_one_attempt() {
    let mut world = world(Some(ADDRESS), LOGIN).await;
    connect(&mut world, json!({"name": "notion"})).await;
    let first = shown_qr(&mut world);
    let deadline = world.owner().deadline();
    let requests = world.app.seen.len();

    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(61)).await;
    tokio::time::resume();
    let repeat = connect(&mut world, json!({"name": " Notion "})).await;

    let starts = world
        .app
        .methods()
        .iter()
        .filter(|&&method| method == "mcpServer/oauth/login")
        .count();
    assert_eq!(starts, 1);
    assert_eq!(world.app.seen.len(), requests);
    assert_eq!(world.app.logins, [Some("notion".to_owned())]);
    assert_eq!(world.rows("connection.login").len(), 0);
    assert_eq!(shown_qr(&mut world), first);
    assert_eq!(world.owner().deadline(), deadline);
    assert!(port_open(world.phone_port));
    let status = world.call(ConnectionTool::Status, json!({})).await;
    assert!(!repeat.is_error);
    assert_eq!(repeat.content, status.content);
    assert_eq!(
        World::text(&repeat),
        "The QR code for Notion is on the screen, waiting for the phone: about 4 minutes left."
    );

    world.owner.as_mut().unwrap().end(&mut world.app).await;
}

#[tokio::test]
async fn one_completion_gives_one_login_row() {
    let mut world = world(Some(ADDRESS), LOGIN).await;
    connect(&mut world, json!({"name": "notion"})).await;
    connect(&mut world, json!({"name": "notion"})).await;
    world
        .owner
        .as_mut()
        .unwrap()
        .login_completed(&mut world.app, "notion", true)
        .await;

    let rows = world.rows("connection.login");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["name"], "notion");
    assert_eq!(rows[0]["success"], true);
    assert_eq!(rows[0]["reason"], "completed");
    assert_eq!(shown_done(&mut world), ("Notion".to_owned(), true));
    assert!(!world.owner().waiting());
    assert!(!port_open(world.phone_port));
    assert_eq!(world.saves.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn connect_completion_closes_front_and_announces() {
    let mut world = world(Some(ADDRESS), LOGIN).await;
    connect(&mut world, json!({"name": "notion"})).await;
    world.screens();
    let owner = world.owner.as_mut().unwrap();
    owner.login_completed(&mut world.app, "notion", true).await;
    assert!(!world.owner().waiting());
    assert!(!port_open(world.phone_port));
    assert_eq!(world.app.logins.last(), Some(&None));
    assert_eq!(shown_done(&mut world), ("Notion".to_owned(), true));
    // The callback URL goes with the front, and the reload starts the server.
    let methods = world.app.methods();
    assert_eq!(
        methods[methods.len() - 3..],
        [
            "config/batchWrite",
            "config/mcpServer/reload",
            "thread/realtime/appendText"
        ]
    );
    assert_eq!(
        edit(&world.app.last("config/batchWrite").params, "mcp_oauth_callback_url"),
        None
    );
    let announce = &world.app.last("thread/realtime/appendText").params;
    assert_eq!(announce["text"], "Notion is connected.");
    assert_eq!(
        (&announce["threadId"], &announce["role"]),
        (&json!(super::fake::THREAD), &json!("user"))
    );
    let rows = world.rows("connection.login");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (&rows[0]["success"], &rows[0]["reason"]),
        (&json!(true), &json!("completed"))
    );
    assert!(!world.trace_text().contains("auth.example.test"));
    assert!(world.codex_quiet());
}

#[tokio::test]
async fn connect_success_saves_last_good() {
    let mut world = world(Some(ADDRESS), LOGIN).await;
    connect(&mut world, json!({"name": "notion"})).await;
    assert_eq!(world.saves.load(Ordering::SeqCst), 0);
    // A failed sign-in keeps nothing.
    let owner = world.owner.as_mut().unwrap();
    owner.login_completed(&mut world.app, "notion", false).await;
    assert_eq!(world.saves.load(Ordering::SeqCst), 0);
    let announce = &world.app.last("thread/realtime/appendText").params;
    assert_eq!(announce["text"], "Signing in to Notion did not finish.");
    connect(&mut world, json!({"name": "notion"})).await;
    let owner = world.owner.as_mut().unwrap();
    owner.login_completed(&mut world.app, "notion", true).await;
    assert_eq!(world.saves.load(Ordering::SeqCst), 1);
    // Disconnecting changes the boot state too.
    let result = world.call(ConnectionTool::Disconnect, json!({"name": "Notion"})).await;
    assert!(!result.is_error);
    assert_eq!(world.saves.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn connect_timeout_cancels_through_codex_listener() {
    let mut world = world(Some(ADDRESS), Duration::from_secs(30)).await;
    let result = connect(&mut world, json!({"name": "notion"})).await;
    assert!(World::text(&result).contains("1 minute."));
    // The clock stands still only between the two checks: the cancel below
    // is real loopback IO with its own deadlines.
    tokio::time::pause();
    let owner = world.owner.as_mut().unwrap();
    // Before its deadline nothing ends.
    owner.expire(&mut world.app).await;
    assert!(world.owner().waiting());
    tokio::time::advance(Duration::from_secs(30)).await;
    tokio::time::resume();
    let owner = world.owner.as_mut().unwrap();
    owner.expire(&mut world.app).await;
    assert_eq!(world.codex_line().await, denial());
    assert!(!world.owner().waiting());
    assert!(!port_open(world.phone_port));
    assert_eq!(shown_done(&mut world), ("Notion".to_owned(), false));
    let announce = &world.app.last("thread/realtime/appendText").params;
    assert!(announce["text"].as_str().unwrap().contains("timed out"));
    let rows = world.rows("connection.login");
    assert_eq!(
        (&rows[0]["success"], &rows[0]["reason"]),
        (&json!(false), &json!("timeout"))
    );
}

#[tokio::test]
async fn second_connect_cancels_the_first() {
    let mut world = world(Some(ADDRESS), LOGIN).await;
    connect(&mut world, json!({"name": "notion"})).await;
    let (first, ..) = shown_qr(&mut world);
    let result = connect(&mut world, json!({"name": "docs", "url": DOCS})).await;
    assert!(!result.is_error, "{}", World::text(&result));
    assert_eq!(world.codex_line().await, denial());
    let (second, service, _, _) = shown_qr(&mut world);
    assert_ne!(first, second);
    assert_eq!(service, "docs");
    let logins = [Some("notion".to_owned()), None, Some("docs".to_owned())];
    assert_eq!(world.app.logins, logins);
    let rows = world.rows("connection.login");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (&rows[0]["name"], &rows[0]["reason"]),
        (&json!("notion"), &json!("replaced"))
    );
    // The first attempt's late completion no longer counts.
    let owner = world.owner.as_mut().unwrap();
    owner.login_completed(&mut world.app, "notion", true).await;
    assert!(world.owner().waiting());
    assert!(port_open(world.phone_port));
}

#[tokio::test]
async fn connect_without_wifi_address_refuses_before_login() {
    let mut world = world(None, LOGIN).await;
    let result = connect(&mut world, json!({"name": "notion"})).await;
    assert!(result.is_error);
    assert!(World::text(&result).contains("not on Wi-Fi"));
    assert_eq!(world.app.methods(), Vec::<&str>::new());
    assert_eq!(world.app.logins, Vec::<Option<String>>::new());
    assert!(!port_open(world.phone_port));
    assert_eq!(world.saved(), Vec::<SettingsConnection>::new());
    assert_eq!(world.screens(), Vec::<UiState>::new());
}

#[tokio::test]
async fn connect_by_url_adds_user_connection() {
    let mut world = world(Some(ADDRESS), LOGIN).await;
    for (args, refusal) in [
        (json!({"name": "docs", "url": "http://mcp.example.test/mcp"}), "https"), // lint-rules: allow-literal a refused plain-HTTP address
        (json!({"name": "no/slash", "url": DOCS}), "cannot be used"),
        (json!({"name": "notion", "url": DOCS}), "already knows"),
        (json!({"name": "docs", "url": DOCS, "extra": 1}), "not accepted"),
    ] {
        let result = connect(&mut world, args).await;
        assert!(result.is_error);
        assert!(World::text(&result).contains(refusal), "{}", World::text(&result));
    }
    assert_eq!(world.app.methods(), Vec::<&str>::new());
    assert_eq!(world.saved(), Vec::<SettingsConnection>::new());
    let result = connect(&mut world, json!({"name": "Docs", "url": DOCS})).await;
    assert!(!result.is_error);
    let saved = SettingsConnection {
        name: "docs".into(),
        url: Some(DOCS.into()),
        approval: None,
        ..Default::default()
    };
    assert_eq!(world.saved(), [saved]);
    let servers = edit(&world.app.last("config/batchWrite").params, "mcp_servers").unwrap();
    assert_eq!(servers["docs"]["url"], DOCS);
    // The resolved list calls it a user connection.
    let list = world.call(ConnectionTool::List, json!({})).await;
    let docs = list.content["connections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "docs")
        .cloned();
    assert_eq!(docs.unwrap()["source"], "user");
}

#[tokio::test]
async fn reconnect_clears_stored_registration_first() {
    let mut world = world(Some(ADDRESS), LOGIN).await;
    world.save_list(vec![SettingsConnection {
        name: "notion".into(),
        url: None,
        approval: None,
        ..Default::default()
    }]);
    let other = r#"{"server_name":"docs","client_id":"d"}"#;
    world.write_tokens(&format!(
        r#"{{"docs|0123456789abcdef":{other},"notion|fedcba9876543210":{{"server_name":"notion","client_id":"n"}}}}"#
    ));
    let result = connect(&mut world, json!({"name": "notion"})).await;
    assert!(!result.is_error);
    // Gone before the app server's config changes, so before the login too.
    assert!(world.app.seen.iter().all(|seen| !seen.notion_tokens));
    assert_eq!(world.tokens(), format!(r#"{{"docs|0123456789abcdef":{other}}}"#));
}
