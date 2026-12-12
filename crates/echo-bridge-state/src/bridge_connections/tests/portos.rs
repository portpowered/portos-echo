//! T3: `connect_service` for Port OS starts the grant owner's own link (MCP
//! connections Task 12), against the synthetic issuer with the real owner.
use super::super::tools::ConnectionTool;
use super::fake::{World, world};
use crate::bridge_mcp::{
    Runtime, Settings,
    bridge_component::{drive, linked},
};
use echo_mcp_auth::{AuthOptions, LinkClient, mock::Mock};
use echo_screen_contract::{UiState, settings_v1::LinkStatusV1};
use serde_json::json;
use std::time::Duration;

/// The grant owner on the world's screen, with no grant yet.
async fn grant_owner(world: &World, mock: &Mock, dir: &std::path::Path) -> Runtime {
    let pairing_file = dir.join("pair");
    std::fs::write(&pairing_file, "synthetic-owner").unwrap();
    let settings = Settings {
        ca_pem: None,
        options: AuthOptions {
            resource_url: format!("{}/mcp", mock.base),
            client_id: LinkClient::Explicit("synthetic-cli".into()),
            scopes: vec!["endpoint:read".into()],
            storage_dir: dir.join("grant"),
            request_timeout: Duration::from_secs(5),
        },
        listen: ([127, 0, 0, 1], 0).into(),
        pairing_file,
    };
    let trace = crate::bridge_trace::Trace::open(&dir.join("grant-trace"), "api_key").unwrap();
    Runtime::open(settings, world.presentation.clone(), trace, None)
        .await
        .unwrap()
}

fn link_requests(mock: &Mock) -> usize {
    let state = mock.state.lock().unwrap();
    state.requests.iter().filter(|r| r.path == "/custom/link").count()
}

fn with_portos(world: &mut World, owner: &Runtime) {
    let connections = world.owner.take().unwrap().with_portos(Some(owner.grant.clone()));
    world.owner = Some(connections);
}

async fn connect_portos(world: &mut World) -> echo_agent_api::ToolResult {
    world.call(ConnectionTool::Connect, json!({"name": "Port OS"})).await
}

#[tokio::test(start_paused = true)]
async fn connect_portos_starts_relink_when_unlinked() {
    drive(async {
        let mock = Mock::bind().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut world = world(Some("echo.test"), Duration::from_secs(300)).await;
        // Without a grant owner there is nothing to link.
        let result = connect_portos(&mut world).await;
        assert!(result.is_error);
        assert_eq!(World::text(&result), "Port OS is not set up on this Echo.");

        let mut owner = grant_owner(&world, &mock, dir.path()).await;
        with_portos(&mut world, &owner);
        assert_eq!(owner.grant.link_status(), LinkStatusV1::LinkRequired);
        world.screens();
        let result = connect_portos(&mut world).await;
        assert!(!result.is_error);
        assert!(World::text(&result).starts_with("The Port OS code is on the Echo's screen."));
        assert!(owner.grant.screen_operation_active());

        // The owner's link puts the issuer's code on the screen.
        let shown = loop {
            if let UiState::LinkCode {
                user_code,
                verification_uri,
                verification_uri_complete,
                ..
            } = world.screen.recv().await.unwrap()
            {
                break (user_code, verification_uri, verification_uri_complete);
            }
        };
        assert_eq!(shown, ("TEST-CODE".into(), format!("{}/approve", mock.base), None));
        assert_eq!(link_requests(&mock), 1);
        let rows = world.rows("connection.connect");
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (&rows[0]["name"], &rows[0]["source"]),
            (&json!("portos"), &json!("portos"))
        );

        // A second ask while it waits starts nothing new.
        let result = connect_portos(&mut world).await;
        assert!(!result.is_error);
        assert!(World::text(&result).starts_with("Port OS is already linking"));
        assert_eq!(link_requests(&mock), 1);
        assert_eq!(world.rows("connection.connect").len(), 1);
        owner.close().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn connect_portos_when_linked_says_so_and_does_nothing() {
    drive(async {
        let mock = Mock::bind().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut world = world(Some("echo.test"), Duration::from_secs(300)).await;
        // The grant owner draws on its own screen here, to tell its states apart.
        let (mut owner, mut grant_screen) = linked(&mock, dir.path()).await;
        with_portos(&mut world, &owner);
        world.screens();
        while grant_screen.try_recv().is_ok() {}
        let requests = mock.state.lock().unwrap().requests.len();

        let result = connect_portos(&mut world).await;
        assert!(!result.is_error);
        assert_eq!(World::text(&result), "Port OS is already connected.");
        // A started link is pending at once, so nothing started.
        assert_eq!(owner.grant.link_status(), LinkStatusV1::Linked);
        assert!(!owner.grant.screen_operation_active());
        assert_eq!(mock.state.lock().unwrap().requests.len(), requests);
        assert_eq!(world.screens(), [] as [UiState; 0]);
        assert!(grant_screen.try_recv().is_err());
        assert_eq!(world.rows("connection.connect"), [] as [serde_json::Value; 0]);
        assert_eq!(world.app.seen.len(), 0);
        owner.close().await;
    })
    .await;
}
