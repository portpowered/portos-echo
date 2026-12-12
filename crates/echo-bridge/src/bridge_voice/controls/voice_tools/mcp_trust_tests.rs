//! T3 configured OAuth/MCP clients against controlled loopback HTTPS peers.
use super::*;
use crate::bridge_mcp::drive;
use crate::bridge_tls_peer::{TlsPeer, approve, assert_mcp_trust_refused, assert_private, assert_tool_receipts};
use crate::bridge_voice::session_tools::END;
use crate::{bridge_health::Health, bridge_mcp::bridge_operations::Operation};

#[tokio::test(start_paused = true)]
async fn t3_portos_explicit_relink_clears_one_scope_diagnosis_and_restores_control() {
    drive(async {
        let peer = TlsPeer::with_scopes(false, echo_config::McpConfig::default().scopes).await;
        let screen = Screen::bind(None).await.unwrap();
        let health = Health::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
        let path = peer.directory.path().join("trace");
        let mut trace = Trace::open(&path, "api_key").unwrap();
        let mut tools = Tools::new(&peer.config, Arc::new(|| 0));
        tools.open(&peer.config, &screen, &mut trace, None).await.unwrap();
        health.set_mcp(tools.grant()).unwrap();
        let owner = tools.runtime.as_ref().unwrap();
        assert_eq!(health_response(&health).await["mcp"], "unlinked");
        relink(owner).await;
        let host = tools.host.as_ref().unwrap();
        let (a, b) = tokio::join!(
            host.call_tool("control", json!({}), "1:t1:u1:a"),
            host.call_tool("control", json!({}), "1:t1:u1:b")
        );
        let expected = ToolResult {
            is_error: true,
            content: json!([{"type":"text","text":
            "mcp.scope_insufficient: control requires message:send. Link Echo to Port OS again to control devices."}]),
        };
        assert_eq!(a, Ok(expected.clone()));
        assert_eq!(b, Ok(expected));
        assert_eq!(health_response(&health).await["mcp"], "relink_for_scope");
        assert_eq!(health_response(&health).await["relink_required"], true);
        health.state.send_modify(|state| state.relink_required = true);
        relink(owner).await;
        assert_eq!(health_response(&health).await["mcp"], "linked");
        assert_eq!(health_response(&health).await["relink_required"], true);
        let action = host.call_tool("control", json!({}), "1:t1:u1:c").await.unwrap();
        assert_eq!(action.content, json!([{"type":"text","text":"accepted"}]));
        assert!(!action.is_error);
        assert_eq!(
            host.call_tool("control", json!({}), "1:t1:u1:c").await,
            Err(ToolError::Denied)
        );
        let rows = scope_rows(&path);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["tool"], "control");
        assert_eq!(rows[0]["missing_scope"], "message:send");
        tools.close().await;
        health.close().await;
        assert_eq!(
            peer.finish().await,
            json!({"link":2,"token":2,"catalog":0,"query":0,"control":3,"effects":1})
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn t3_portos_generic_forbidden_and_unauthorized_preserve_auth_behavior() {
    drive(async {
        let peer = TlsPeer::start(false).await;
        let screen = Screen::bind(None).await.unwrap();
        let path = peer.directory.path().join("trace");
        let mut trace = Trace::open(&path, "api_key").unwrap();
        let mut tools = Tools::new(&peer.config, Arc::new(|| 0));
        tools.open(&peer.config, &screen, &mut trace, None).await.unwrap();
        let owner = tools.runtime.as_ref().unwrap();
        relink(owner).await;
        let host = tools.host.as_ref().unwrap();
        for mode in ["forbidden", "unknown", "unauthorized"] {
            let key = format!("1:t1:u{}:{mode}", mode.len());
            assert_eq!(
                host.call_tool("control", json!({"mode":mode}), &key).await,
                Err(ToolError::Unauthorized)
            );
            assert_eq!(
                owner.grant.health_status(),
                if mode == "unauthorized" { "unlinked" } else { "linked" }
            );
        }
        assert_eq!(
            host.call_tool("endpoint_query", json!({}), "1:t1:u5:query").await,
            Err(ToolError::Unauthorized)
        );
        assert_eq!(scope_rows(&path).len(), 0);
        tools.close().await;
        assert_eq!(
            peer.finish().await,
            json!({"link":1,"token":1,"catalog":0,"query":0,"control":3})
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn t3_portos_unlinked_catalog_omits_server_tools_then_discovers_after_link() {
    drive(async {
        let peer = TlsPeer::start(false).await;
        let screen = Screen::bind(None).await.unwrap();
        let path = peer.directory.path().join("trace");
        let mut trace = Trace::open(&path, "api_key").unwrap();
        let mut tools = Tools::new(&peer.config, Arc::new(|| 0));
        tools.allowed = vec!["endpoint_query".into()];
        tools.open(&peer.config, &screen, &mut trace, None).await.unwrap();
        // No grant: the call still gets its session tools, and nothing is cached.
        for _ in 0..2 {
            let catalog = tools.catalog().await.unwrap();
            assert_eq!(catalog.resolve("endpoint_query"), None);
            assert_eq!(catalog.resolve(END), Some(END));
        }
        let rows: Vec<Value> = std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|row| row["event"] == "mcp.tools_list.unavailable")
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["server"], peer.config.mcp.server[0].name.as_str());
        assert_eq!(rows[0]["reason"], "unlinked");
        // No token was requested, so the grant is not rejected and one link suffices.
        let owner = tools.runtime.as_ref().unwrap();
        assert!(!owner.grant.blocked());
        approve(owner).await;
        let catalog = tools.catalog().await.unwrap();
        assert_eq!(catalog.resolve("endpoint_query"), Some("endpoint_query"));
        tools.close().await;
        assert_eq!(peer.finish().await, json!({"link":1,"token":1,"catalog":1,"query":0}));
    })
    .await;
}

async fn relink(owner: &bridge_mcp::Runtime) {
    let mut receipt = owner.operator.start(Operation::Link).ok().unwrap();
    assert!(matches!(
        receipt.progress.recv().await,
        Some(echo_screen_contract::UiState::LinkCode { .. })
    ));
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(receipt.result.await.unwrap(), Ok("linked"));
}

async fn health_response(health: &Health) -> Value {
    let origin = "http://127.0.0.1";
    reqwest::get(format!("{origin}:{}/healthz", health.address.port()))
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

fn scope_rows(path: &std::path::Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == "mcp.scope_insufficient")
        .collect()
}

#[tokio::test(start_paused = true)]
async fn t3_mcp_configured_https_link_catalog_query_and_reload() {
    Box::pin(drive(async {
        let peer = TlsPeer::start(false).await;
        let config = &peer.config;
        let screen = Screen::bind(None).await.unwrap();
        let mut trace = Trace::open(&peer.directory.path().join("trace"), "api_key").unwrap();
        let mut tools = Tools::new(config, Arc::new(|| 0));
        tools.open(config, &screen, &mut trace, None).await.unwrap();
        approve(tools.runtime.as_ref().unwrap()).await;
        let path = config.mcp.state_dir.as_ref().unwrap().join("grant.json");
        let stored = std::fs::read(&path).unwrap();
        assert_private(&path);
        let host = tools.host.as_ref().unwrap();
        let specs = host.list_tools().await.unwrap();
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].name, "endpoint_query");
        assert_eq!(specs[0].input_schema, json!({"type":"object","properties":{}}));
        let result = host.call_tool("endpoint_query", json!({}), "1:t1:u1:c").await.unwrap();
        assert!(!result.is_error);
        assert_eq!(result.content, json!([{"type":"text","text":"synthetic-query-result"}]));
        assert_mcp_trust_refused(tools.runtime.as_ref().unwrap(), config).await;
        tools.close().await;
        tools.open(config, &screen, &mut trace, None).await.unwrap();
        assert_eq!(
            tools.host.as_ref().unwrap().list_tools().await.unwrap()[0].name,
            "endpoint_query"
        );
        assert_eq!(std::fs::read(path).unwrap(), stored);
        tools.close().await;
        assert_eq!(peer.finish().await, json!({"link":1,"token":1,"catalog":2,"query":1}));
    }))
    .await;
}

#[tokio::test(start_paused = true)]
async fn t3_mcp_receipts_count_returns_exclude_payloads_and_never_replay() {
    drive(async {
        let mut peer = TlsPeer::start(false).await;
        let screen = Screen::bind(None).await.unwrap();
        let path = peer.directory.path().join("trace");
        let mut trace = Trace::open(&path, "api_key").unwrap();
        let mut tools = Tools::new(&peer.config, Arc::new(|| 0));
        tools.open(&peer.config, &screen, &mut trace, None).await.unwrap();
        approve(tools.runtime.as_ref().unwrap()).await;
        tools.catalog().await.unwrap();
        tools.catalog().await.unwrap(); // The process catalog is cached.
        let host = tools.host.as_ref().unwrap();
        let key = "1:t1:u1:c";
        let result = host.call_tool("endpoint_query", json!({}), key).await.unwrap();
        assert_eq!(result.content, json!([{"type":"text","text":"synthetic-query-result"}]));
        assert!(!result.is_error);
        assert_eq!(
            host.call_tool("endpoint_query", json!({}), key).await,
            Err(ToolError::Denied)
        );
        assert!(
            host.call_tool("endpoint_query", json!({"mode":"error"}), "1:t1:u1:e")
                .await
                .unwrap()
                .is_error
        );
        for (mode, key, error) in [
            ("http", "1:t1:u1:h", ToolError::Server("http_status:503".into())), // lint-rules: allow-literal typed HTTP status assertion, never a network address
            ("malformed", "1:t1:u1:m", ToolError::Transport),
        ] {
            assert_eq!(
                host.call_tool("endpoint_query", json!({"mode":mode}), key).await,
                Err(error)
            );
        }
        {
            let pending = host.call_tool("endpoint_query", json!({"mode":"pending"}), "1:t1:u1:p");
            tokio::pin!(pending);
            tokio::select! {
                () = peer.pending() => (),
                result = &mut pending => panic!("pending tool returned: {result:?}"),
            }
        } // Cancellation drops the actual in-flight HTTP future.
        tools.close().await;
        assert_tool_receipts(
            &path,
            &["c", "e", "h", "m", "p"],
            &[(1, "success"), (2, "error"), (3, "error"), (4, "error")],
        );
        assert_eq!(peer.finish().await, json!({"link":1,"token":1,"catalog":1,"query":5}));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn t3_mcp_receipts_correlate_overlapping_calls_completed_out_of_order() {
    drive(async {
        let mut peer = TlsPeer::start(false).await;
        let screen = Screen::bind(None).await.unwrap();
        let path = peer.directory.path().join("trace");
        let mut trace = Trace::open(&path, "api_key").unwrap();
        let mut tools = Tools::new(&peer.config, Arc::new(|| 0));
        tools.open(&peer.config, &screen, &mut trace, None).await.unwrap();
        approve(tools.runtime.as_ref().unwrap()).await;
        tools.catalog().await.unwrap();
        let host = tools.host.as_ref().unwrap();
        {
            let first = host.call_tool("endpoint_query", json!({"mode":"pending"}), "1:t1:u1:a");
            tokio::pin!(first);
            tokio::select! {
                () = peer.pending() => (),
                result = &mut first => panic!("pending tool returned: {result:?}"),
            }
            assert!(
                !host
                    .call_tool("endpoint_query", json!({}), "1:t1:u1:b")
                    .await
                    .unwrap()
                    .is_error
            );
            peer.release().await;
            assert!(!first.await.unwrap().is_error);
        }
        tools.close().await;
        assert_tool_receipts(&path, &["a", "b"], &[(2, "success"), (1, "success")]);
        assert_eq!(peer.finish().await, json!({"link":1,"token":1,"catalog":1,"query":2}));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn t3_mcp_configured_oauth_refuses_missing_invalid_untrusted_and_wrong_hostname() {
    Box::pin(drive(async {
        let mut peer = TlsPeer::start(false).await;
        let unrelated = TlsPeer::start(false).await;
        let wrong_host = TlsPeer::start(true).await;
        let trusted = peer.config.codex.ca_file.clone();
        let invalid = peer.directory.path().join("invalid.pem");
        std::fs::write(&invalid, b"invalid PEM").unwrap();
        let screen = Screen::bind(None).await.unwrap();
        let mut trace = Trace::open(&peer.directory.path().join("trace"), "api_key").unwrap();
        for ca in [
            None,
            Some(invalid),
            unrelated.config.codex.ca_file.clone(),
            Some(peer.directory.path().join("missing.pem")),
        ] {
            peer.config.codex.ca_file = ca;
            let mut tools = Tools::new(&peer.config, Arc::new(|| 0));
            assert!(matches!(
                tools.open(&peer.config, &screen, &mut trace, None).await,
                Err(Error::Input | Error::Mcp(echo_mcp_auth::AuthError::Transport))
            ));
            assert!(!peer.config.mcp.state_dir.as_ref().unwrap().exists());
            tools.close().await;
        }
        peer.config.codex.ca_file = trusted;
        let mut tools = Tools::new(&wrong_host.config, Arc::new(|| 0));
        assert!(matches!(
            tools.open(&wrong_host.config, &screen, &mut trace, None).await,
            Err(Error::Mcp(echo_mcp_auth::AuthError::Transport))
        ));
        assert!(!wrong_host.config.mcp.state_dir.as_ref().unwrap().exists());
        tools.close().await;
        let zero = json!({"link":0,"token":0,"catalog":0,"query":0});
        assert_eq!(peer.finish().await, zero);
        assert_eq!(unrelated.finish().await, zero);
        assert_eq!(wrong_host.finish().await, zero);
    }))
    .await;
}

#[path = "settings_admission.rs"]
mod settings_admission;

#[tokio::test(start_paused = true)]
async fn t3_portos_own_snapshot_is_served_locally_and_other_targets_reach_portos() {
    use crate::bridge_endpoint::own_tests::{COMPACT, FRAME, FULL, OTHER, own_camera};
    drive(async {
        let peer = TlsPeer::with_scopes(false, echo_config::McpConfig::default().scopes).await;
        let screen = Screen::bind(None).await.unwrap();
        let path = peer.directory.path().join("trace");
        let mut trace = Trace::open(&path, "api_key").unwrap();
        let (own, camera) = own_camera(Some(FULL));
        let mut tools = Tools::new(&peer.config, Arc::new(|| 0)).with_own_camera(Some(own));
        tools.open(&peer.config, &screen, &mut trace, None).await.unwrap();
        relink(tools.runtime.as_ref().unwrap()).await;
        let host = tools.host.as_ref().unwrap();
        let snapshot =
            |id: &str| json!({"id":id,"message":"snapshot/get-snapshot@1.0","payload":{},"waitForResult":true});
        let local = host.call_tool("control", snapshot(COMPACT), "1:t1:u1:a").await.unwrap();
        assert!(!local.is_error);
        assert_eq!(
            local.content[1],
            json!({"type":"image","data":FRAME,"mimeType":"image/jpeg"})
        );
        assert_eq!(camera.captures(), 1);
        // The peer answers the first control after one link with a scope refusal.
        let forwarded = host.call_tool("control", snapshot(OTHER), "1:t1:u1:b").await.unwrap();
        assert!(forwarded.is_error);
        assert_eq!(camera.captures(), 1);
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains(FRAME));
        assert_eq!(raw.matches("\"endpoint.snapshot_local\"").count(), 1);
        tools.close().await;
        assert_eq!(
            peer.finish().await,
            json!({"link":1,"token":1,"catalog":0,"query":0,"control":1})
        );
    })
    .await;
}

/// T3: the whole local chain as the delegated model sees it. A `control`
/// call through the dispatcher reaches this Echo's camera, never Port OS, and
/// comes back as one `InputImage` whose data URL holds the camera's exact
/// bytes; the trace keeps the size and never the frame.
#[tokio::test(start_paused = true)]
async fn own_snapshot_output_carries_the_image() {
    use crate::bridge_endpoint::own_tests::{COMPACT, FULL, JPEG, own_camera};
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use echo_delegation::codex_dispatch::{Catalog, Dispatcher};
    use std::{io::Write, os::unix::fs::PermissionsExt, path::Path};
    drive(async {
        let peer = TlsPeer::with_scopes(false, echo_config::McpConfig::default().scopes).await;
        let screen = Screen::bind(None).await.unwrap();
        let path = peer.directory.path().join("trace");
        let mut trace = Trace::open(&path, "api_key").unwrap();
        let (own, camera) = own_camera(Some(FULL));
        let own = own.with_media(crate::media::MediaFiles::new(peer.directory.path()));
        let mut tools = Tools::new(&peer.config, Arc::new(|| 0)).with_own_camera(Some(own));
        tools.open(&peer.config, &screen, &mut trace, None).await.unwrap();
        relink(tools.runtime.as_ref().unwrap()).await;
        let control = ToolSpec {
            name: "control".into(),
            description: "Port OS control".into(),
            input_schema: json!({"type":"object"}),
        };
        let catalog = Catalog::new(vec![control], &["control".into()]).unwrap();
        let alias = catalog.tools()[0].name.clone();
        let host = tools.host.clone().unwrap();
        let mut dispatcher = Dispatcher::new(host, catalog, "thread-1".into()).unwrap();
        dispatcher.start_turn("thread-1", "turn-1").unwrap();
        let call = serde_json::from_value(json!({"threadId":"thread-1","turnId":"turn-1","callId":"call-1",
            "tool":alias,"arguments":{"id":COMPACT,"message":"snapshot/get-snapshot","waitForResult":true}}))
        .unwrap();
        let result = serde_json::to_value(dispatcher.dispatch(&call).await).unwrap();
        assert_eq!(result["success"], true);
        let items = result["contentItems"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["type"], "inputText");
        let body: Value = serde_json::from_str(items[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["status"], "SUCCEEDED");
        assert_eq!(items[1]["type"], "inputImage");
        let url = items[1]["imageUrl"].as_str().unwrap();
        let encoded = url.strip_prefix("data:image/jpeg;base64,").unwrap();
        assert_eq!(STANDARD.decode(encoded).unwrap(), JPEG);
        let saved = &body["results"][0]["message"]["body"];
        let file = Path::new(saved["path"].as_str().unwrap());
        assert_eq!(file.parent().unwrap(), peer.directory.path().join("media/photos"));
        assert_eq!(std::fs::read(file).unwrap(), STANDARD.decode(encoded).unwrap());
        assert_eq!(std::fs::metadata(file).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(camera.captures(), 1);
        assert_snapshot_receipts(&path);
        tools.close().await;
        // Port OS saw the link and its token, and no control call left the bridge.
        assert_eq!(peer.finish().await, json!({"link":1,"token":1,"catalog":0,"query":0}));
        writeln!(
            std::io::stdout(),
            "S11 snapshot component: photo_receipts=1 tool_images=1 exact_jpeg_bytes=4 mode=0600"
        )
        .unwrap();
    })
    .await;
}

fn assert_snapshot_receipts(path: &std::path::Path) {
    use crate::bridge_endpoint::own_tests::{FRAME, JPEG};
    let raw = std::fs::read_to_string(path).unwrap();
    assert!(!raw.contains(FRAME) && !raw.contains("base64,"));
    let saves: Vec<Value> = raw
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == "media.saved")
        .map(|row| row["kind"].clone())
        .collect();
    assert_eq!(saves, [json!("photo")]);
    let local: Vec<Value> = raw
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == "endpoint.snapshot_local")
        .collect();
    assert_eq!(local.len(), 1);
    assert_eq!(
        (&local[0]["code"], &local[0]["jpeg_bytes"]),
        (&json!("OK"), &json!(JPEG.len()))
    );
}
