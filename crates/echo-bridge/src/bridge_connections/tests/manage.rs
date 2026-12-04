//! T3: listing, ending, cancelling, disconnecting and approval on a fake app
//! server; the driver runs the owner as the call's tool session would.
use super::super::{
    driver::{ConnectionDriver, ConnectionWiring, Outgoing},
    owner::AppServer,
    tools::{ConnectionRequest, ConnectionTool},
};
use super::fake::{DOCS, World, denial, edit, port_open, pump, world};
use crate::bridge_mcp::bridge_presentation::Face;
use echo_config::{ApprovalMode, SettingsConnection};
use echo_screen_contract::UiState;
use serde_json::json;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

const LOGIN: Duration = Duration::from_secs(300);

fn docs(approval: Option<ApprovalMode>) -> SettingsConnection {
    SettingsConnection {
        name: "docs".into(),
        url: Some(DOCS.into()),
        approval,
    }
}

/// The owner moved into a driver, as one call's tool session holds it.
fn driver(world: &mut World) -> (ConnectionDriver, mpsc::Sender<ConnectionRequest>) {
    let (requests, receiver) = mpsc::channel(1);
    let wiring = ConnectionWiring {
        owner: world.owner.take().unwrap(),
        requests: receiver,
        cancels: Some(world.presentation.connect_cancels()),
    };
    (ConnectionDriver::new(wiring, super::fake::THREAD.into()), requests)
}

#[tokio::test]
async fn list_shows_catalog_and_user_with_states() {
    let mut world = world(Some("echo.test"), LOGIN).await;
    world.save_list(vec![docs(None)]);
    world.app.statuses = vec![json!({"name": "docs", "authStatus": "oAuth"})];
    let result = world.call(ConnectionTool::List, json!({})).await;
    assert!(!result.is_error);
    let rows = result.content["connections"].as_array().unwrap();
    let row = |name: &str| rows.iter().find(|row| row["name"] == name).unwrap().clone();
    assert_eq!(
        row("docs"),
        json!({"name":"docs","display_name":"docs","source":"user","state":"connected"})
    );
    assert_eq!(
        row("notion"),
        json!({"name":"notion","display_name":"Notion","source":"catalog","state":"available"})
    );
    let text = World::text(&result);
    assert!(
        text.contains("Notion available") && text.contains("docs connected"),
        "{text}"
    );
    assert_eq!(
        world.app.last("mcpServerStatus/list").params["detail"],
        "toolsAndAuthOnly"
    );
    // A saved server with no sign-in yet, and a waiting connect.
    world.app.statuses = vec![json!({"name": "docs", "authStatus": "notLoggedIn"})];
    world.call(ConnectionTool::Connect, json!({"name": "notion"})).await;
    let result = world.call(ConnectionTool::List, json!({})).await;
    let rows = result.content["connections"].as_array().unwrap();
    let state = |name: &str| rows.iter().find(|row| row["name"] == name).unwrap()["state"].clone();
    assert_eq!(
        (state("docs"), state("notion")),
        (json!("needs_sign_in"), json!("connecting"))
    );
}

#[tokio::test]
async fn explicit_end_cancels_login_and_idle_end_waits() {
    let mut world = world(Some("echo.test"), LOGIN).await;
    world.call(ConnectionTool::Connect, json!({"name": "notion"})).await;
    let (mut driver, requests) = driver(&mut world);
    // While the phone may still sign in, an idle session stays open.
    assert!(driver.waiting());
    let status = request(&mut driver, &mut world, &requests, ConnectionTool::Status, json!({})).await;
    assert!(World::text(&status).contains("waiting for the phone"));
    assert!(driver.waiting());
    // The call ends: the login ends with it, without the call's IO.
    let before = world.app.seen.len();
    driver.finish().await;
    assert!(!driver.waiting());
    assert_eq!(world.codex_line().await, denial());
    assert!(!port_open(world.phone_port));
    assert_eq!(world.app.seen.len(), before);
    assert!(!matches!(world.screens().last(), Some(UiState::Connect { .. })));
    let rows = world.rows("connection.login");
    assert_eq!(
        (&rows[0]["success"], &rows[0]["reason"]),
        (&json!(false), &json!("ended"))
    );
}

/// Send one tool call through the driver's request channel, acting as the
/// call for its app-server requests until the answer comes.
async fn request(
    driver: &mut ConnectionDriver,
    world: &mut World,
    requests: &mpsc::Sender<ConnectionRequest>,
    tool: ConnectionTool,
    args: serde_json::Value,
) -> echo_agent_api::ToolResult {
    let (reply, mut answer) = oneshot::channel();
    requests.send(ConnectionRequest { tool, args, reply }).await.unwrap();
    loop {
        tokio::select! {
            result = &mut answer => return result.unwrap(),
            outgoing = tokio::time::timeout(Duration::from_secs(5), driver.next()) => match outgoing.unwrap() {
                Outgoing::Request { method, params } => {
                    let reply = world.app.request(&method, params).await;
                    driver.reply(reply);
                }
                Outgoing::Login(name) => world.app.await_login(name.as_deref()),
            },
        }
    }
}

#[tokio::test]
async fn cancel_action_from_screen_cancels() {
    let mut world = world(Some("echo.test"), LOGIN).await;
    world.call(ConnectionTool::Connect, json!({"name": "notion"})).await;
    let Some(UiState::Connect { attempt_id, .. }) = world.screens().pop() else {
        unreachable!("no QR code on screen");
    };
    let (mut driver, _requests) = driver(&mut world);
    // A stale attempt's cancel is ignored.
    world.presentation.cancel_connect("connect-0-stale").unwrap();
    let idle = |driver: &ConnectionDriver| !driver.waiting();
    let pumped = tokio::time::timeout(Duration::from_millis(200), pump(&mut driver, &mut world.app, idle));
    assert!(pumped.await.is_err());
    assert!(world.codex_quiet());
    world.presentation.cancel_connect(&attempt_id).unwrap();
    pump(&mut driver, &mut world.app, |driver| !driver.waiting()).await;
    assert_eq!(world.codex_line().await, denial());
    assert!(!port_open(world.phone_port));
    assert_eq!(*world.presentation.faces().borrow(), Face::Shown);
    assert!(!matches!(world.screens().last(), Some(UiState::Connect { .. })));
    let rows = world.rows("connection.login");
    assert_eq!(
        (&rows[0]["success"], &rows[0]["reason"]),
        (&json!(false), &json!("cancelled"))
    );
    // The callback URL is gone from the app server's config.
    assert_eq!(
        edit(&world.app.last("config/batchWrite").params, "mcp_oauth_callback_url"),
        None
    );
}

#[tokio::test]
async fn disconnect_removes_config_and_tokens() {
    let mut world = world(Some("echo.test"), LOGIN).await;
    world.save_list(vec![docs(None)]);
    let notion = r#"{"server_name":"notion","client_id":"n","scopes":["a","b"]}"#;
    world.write_tokens(&format!(
        r#"{{"docs|0123456789abcdef":{{"server_name":"docs"}},"notion|fedcba9876543210":{notion}}}"#
    ));
    let result = world.call(ConnectionTool::Disconnect, json!({"name": "Docs"})).await;
    assert!(!result.is_error);
    assert_eq!(World::text(&result), "docs is disconnected.");
    assert_eq!(world.saved(), Vec::<SettingsConnection>::new());
    assert_eq!(world.app.methods(), ["config/batchWrite", "config/mcpServer/reload"]);
    let servers = edit(&world.app.seen[0].params, "mcp_servers").unwrap();
    assert_eq!(servers, &json!({}));
    // Other servers' entries keep their exact bytes.
    assert_eq!(world.tokens(), format!(r#"{{"notion|fedcba9876543210":{notion}}}"#));
    let rows = world.rows("connection.disconnect");
    assert_eq!(
        (&rows[0]["name"], &rows[0]["tokens_removed"]),
        (&json!("docs"), &json!(1))
    );
    let again = world.call(ConnectionTool::Disconnect, json!({"name": "docs"})).await;
    assert!(again.is_error);
}

#[tokio::test]
async fn set_approval_writes_overlay_and_codex_mode() {
    let mut world = world(Some("echo.test"), LOGIN).await;
    world.save_list(vec![docs(None)]);
    let args = json!({"name": "docs", "mode": "read_only"});
    let result = world.call(ConnectionTool::Approval, args).await;
    assert!(!result.is_error);
    assert_eq!(world.saved(), [docs(Some(ApprovalMode::ReadOnly))]);
    assert_eq!(world.app.methods(), ["config/batchWrite", "config/mcpServer/reload"]);
    let servers = edit(&world.app.seen[0].params, "mcp_servers").unwrap();
    assert_eq!(servers["docs"]["default_tools_approval_mode"], "writes");
    let rows = world.rows("connection.approval");
    assert_eq!((&rows[0]["name"], &rows[0]["mode"]), (&json!("docs"), &json!("writes")));
    let refused = world
        .call(ConnectionTool::Approval, json!({"name": "docs", "mode": "sometimes"}))
        .await;
    assert!(refused.is_error);
    let unknown = world
        .call(ConnectionTool::Approval, json!({"name": "notion", "mode": "approve"}))
        .await;
    assert!(World::text(&unknown).contains("Connect that service first"));
}
