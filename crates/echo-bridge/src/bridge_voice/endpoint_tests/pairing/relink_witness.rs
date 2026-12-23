//! T3: a new Port OS sign-in pairs the endpoint again. Port OS records the
//! auth link on the device authorization a pairing exchange came from, and a
//! sign-in is a new device authorization, so the gateway admits only tokens
//! refreshed after an exchange made under the current sign-in.
use super::*;
use gateway_test_peer::GatewayEvent;
use setup_tests::{lifecycle, wait_event, wait_warning};

const CONNECTED: &str = "This Echo is connected to Port OS.";

/// Sign in again through the bridge's link operation, as Settings does.
async fn sign_in(owner: &bridge_mcp::Runtime) {
    let mut started = None;
    for _ in 0..500 {
        started = owner
            .operator
            .start(bridge_mcp::bridge_operations::Operation::Link)
            .ok();
        if started.is_some() {
            break;
        }
        advance(Duration::from_millis(10)).await;
    }
    let mut operation = started.unwrap();
    let instructions = operation.progress.recv().await.unwrap();
    assert!(matches!(instructions, echo_screen_contract::UiState::LinkCode { .. }));
    advance(Duration::from_secs(5)).await;
    assert_eq!(operation.result.await.unwrap().unwrap(), "linked");
}

/// The next gateway event within `limit` of paused time.
async fn next_event(gateway: &mut Gateway, limit: Duration) -> Option<GatewayEvent> {
    let deadline = Instant::now() + limit;
    loop {
        if let Ok(event) = gateway.received.try_recv() {
            return Some(event);
        }
        if Instant::now() >= deadline {
            return None;
        }
        advance(Duration::from_millis(10)).await;
    }
}

/// The gateway admitted the next upgrade: its Bearer was current and carried
/// the auth-link claim (the peer closes any other with 4403).
async fn assert_admitted(gateway: &mut Gateway) {
    let event = next_event(gateway, Duration::from_secs(30)).await;
    assert!(
        matches!(&event, Some(GatewayEvent::Upgrade(path, _, false)) if path == gateway_test_peer::PATH),
        "expected an admitted upgrade, got {event:?}"
    );
}

/// The bodies of every pairing exchange Port OS answered, in order.
fn exchanges(mock: &Mock) -> Vec<Value> {
    mock.state
        .lock()
        .unwrap()
        .requests
        .iter()
        .filter(|request| request.path == "/plugin-auth-code-exchanges")
        .filter_map(|request| request.json.clone())
        .collect()
}

async fn paired(home: &Path, mock: &Mock, gateway: &mut Gateway, owner: &bridge_mcp::Runtime) -> Settings {
    let settings = Settings::open(home, mock, gateway, owner.grant.clone()).await;
    settings.save(true, "Hall Echo").await;
    gateway.assert_upgrade(CLAIMED).await;
    assert_installed(home, mock).await;
    settings
}

/// A new sign-in while the endpoint serves the installation an earlier one
/// made re-runs the exchange once, renewing that link, then connects with a
/// claimed token and stays connected: no 4403.
#[tokio::test(start_paused = true)]
async fn t3_endpoint_new_sign_in_renews_the_installed_link_once() {
    Box::pin(bridge_mcp::drive(async {
        let home = tempfile::tempdir().unwrap();
        let mock = Mock::bind_at_epoch(EPOCH).await.unwrap();
        mock.enable_endpoint_audience().unwrap();
        let mut owner = registered(&mock, home.path()).await;
        let mut gateway = Gateway::open(&mock).await;
        let settings = paired(home.path(), &mock, &mut gateway, &owner).await;
        sign_in(&owner).await;
        let event = next_event(&mut gateway, Duration::from_secs(30)).await;
        assert_eq!(
            event,
            Some(GatewayEvent::Disconnected),
            "the old sign-in's connection ends"
        );
        assert_admitted(&mut gateway).await;
        let sent = exchanges(&mock);
        assert_eq!(sent.len(), 2, "exactly one exchange for the new sign-in");
        assert_eq!(sent[1]["authLinkId"], LINK);
        assert_eq!(sent[1]["pluginAuthenticationData"]["deviceName"], "Hall Echo");
        assert_eq!(
            sent[1]["pluginAuthenticationData"]["deviceId"],
            sent[0]["pluginAuthenticationData"]["deviceId"]
        );
        assert_eq!(next_event(&mut gateway, Duration::from_secs(120)).await, None);
        wait_warning(&settings, CONNECTED).await;
        let install = read_install(home.path());
        assert_eq!(install["installation"]["authLinkId"], LINK);
        assert_eq!(
            install["installation"]["endpointId"],
            echo_mcp_auth::mock::ECHO_ENDPOINT_ID
        );
        let rows = lifecycle(home.path());
        let closes = rows
            .iter()
            .filter(|row| row["event"] == "endpoint.gateway_closed")
            .count();
        assert_eq!(closes, 0, "no gateway close was traced: {rows:?}");
        settings.close().await;
        owner.close().await;
    }))
    .await;
}

/// Settings unlink stops the endpoint; the next sign-in starts pairing again
/// and the new device authorization's install connects.
#[tokio::test(start_paused = true)]
async fn t3_endpoint_sign_in_after_unlink_restarts_pairing() {
    Box::pin(bridge_mcp::drive(async {
        let home = tempfile::tempdir().unwrap();
        let mock = Mock::bind_at_epoch(EPOCH).await.unwrap();
        mock.enable_endpoint_audience().unwrap();
        let mut owner = registered(&mock, home.path()).await;
        let mut gateway = Gateway::open(&mock).await;
        let settings = paired(home.path(), &mock, &mut gateway, &owner).await;
        let device_id = read_install(home.path())["deviceId"].clone();
        settings.unlink().await;
        gateway.assert_disconnect().await;
        assert_unlinked(home.path(), &settings, device_id.clone()).await;
        assert_eq!(next_event(&mut gateway, Duration::from_secs(5)).await, None);
        sign_in(&owner).await;
        assert_admitted(&mut gateway).await;
        let sent = exchanges(&mock);
        assert_eq!(sent.len(), 2, "one install for the new sign-in");
        assert_eq!(sent[1]["authLinkId"], Value::Null);
        assert_eq!(sent[1]["pluginAuthenticationData"]["deviceId"], device_id);
        wait_warning(&settings, CONNECTED).await;
        assert_eq!(read_install(home.path())["installation"]["authLinkId"], LINK);
        settings.close().await;
        owner.close().await;
    }))
    .await;
}

/// A link Port OS refuses for the current sign-in (its tokens lose the claim
/// although that sign-in paired) stops after one refreshed retry. Pairing then
/// tries the same installation again with backoff; nothing re-exchanges.
#[tokio::test(start_paused = true)]
async fn t3_endpoint_forbidden_link_stops_then_pairs_again() {
    Box::pin(bridge_mcp::drive(async {
        let home = tempfile::tempdir().unwrap();
        let mock = Mock::bind_at_epoch(EPOCH).await.unwrap();
        mock.enable_endpoint_audience().unwrap();
        let mut owner = registered(&mock, home.path()).await;
        let mut gateway = Gateway::open(&mock).await;
        let settings = paired(home.path(), &mock, &mut gateway, &owner).await;
        {
            let mut state = mock.state.lock().unwrap();
            state.endpoint.linked_keys.clear();
            state.endpoint.claimed.clear();
        }
        gateway.cycle().await;
        gateway.assert_disconnect().await;
        for _ in 0..2 {
            let event = next_event(&mut gateway, Duration::from_secs(30)).await;
            assert!(matches!(event, Some(GatewayEvent::Forbidden(_))), "got {event:?}");
        }
        wait_warning(&settings, UNAVAILABLE).await;
        let event = next_event(&mut gateway, Duration::from_secs(30)).await;
        assert!(
            matches!(event, Some(GatewayEvent::Forbidden(_))),
            "pairs again: {event:?}"
        );
        assert_eq!(exchanges(&mock).len(), 1);
        let rows = wait_event(home.path(), "endpoint.pair_failed").await;
        let first = rows.iter().find(|row| row["event"] == "endpoint.pair_failed");
        assert_eq!(
            first,
            Some(&json!({"event":"endpoint.pair_failed","reason":"unavailable","attempt":1,"retry":true}))
        );
        let closes: Vec<_> = rows
            .iter()
            .filter(|row| row["event"] == "endpoint.gateway_closed")
            .map(|row| (row["close_code"].clone(), row["next"].clone()))
            .take(3)
            .collect();
        assert_eq!(
            closes,
            [
                (json!(4000), json!("reconnect")),
                (json!(4403), json!("reconnect")),
                (json!(4403), json!("stop")),
            ]
        );
        settings.close().await;
        owner.close().await;
    }))
    .await;
}

/// A token refresh that dies in transit while the gateway reconnects is not a
/// relink: the link retries with backoff, the grant stays in memory and on
/// disk, and the gateway connects again once the token endpoint answers.
#[tokio::test(start_paused = true)]
async fn t3_endpoint_token_lost_in_transit_keeps_the_grant_and_reconnects() {
    Box::pin(bridge_mcp::drive(async {
        let home = tempfile::tempdir().unwrap();
        let mock = Mock::bind_at_epoch(EPOCH).await.unwrap();
        mock.enable_endpoint_audience().unwrap();
        let mut owner = registered(&mock, home.path()).await;
        let mut gateway = Gateway::open(&mock).await;
        let settings = paired(home.path(), &mock, &mut gateway, &owner).await;
        // Bring the endpoint token within its refresh margin before any refresh report.
        for _ in 0..55 {
            advance(Duration::from_secs(60)).await;
        }
        advance(Duration::from_secs(5)).await;
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        let refreshes = mock.refreshes();
        mock.state.lock().unwrap().drop_next = Some("/custom/token".into());
        gateway.drop_connection();
        let rows = wait_event(home.path(), "endpoint.gateway_failed").await;
        let failed: Vec<_> = rows
            .iter()
            .filter(|row| row["event"] == "endpoint.gateway_failed")
            .collect();
        assert_eq!(
            failed,
            [
                &json!({"event":"endpoint.gateway_failed","reason":"token_transport","http_class":null,
                "http_status":null,"attempt":1,"retry":true})
            ]
        );
        assert_eq!(mock.refreshes(), refreshes + 1);
        assert_eq!(owner.grant.health_status(), "linked", "the grant stays in memory");
        let durable: Value = serde_json::from_slice(&fs::read(home.path().join("grant.json")).unwrap()).unwrap();
        assert!(durable["grant"]["refresh_token"].is_string(), "the grant stays on disk");
        assert_eq!(gateway.received.try_recv().ok(), Some(GatewayEvent::Disconnected));
        assert_admitted(&mut gateway).await;
        wait_warning(&settings, CONNECTED).await;
        assert_eq!(mock.refreshes(), refreshes + 2);
        let statuses: Vec<_> = lifecycle(home.path())
            .into_iter()
            .filter_map(|row| row["status"].as_str().map(String::from))
            .collect();
        assert!(!statuses.iter().any(|status| status == "relink"), "{statuses:?}");
        assert_eq!(statuses.last().map(String::as_str), Some("connected"));
        settings.close().await;
        owner.close().await;
    }))
    .await;
}

/// A token refresh that fails while the endpoint pairs after a restart, as at
/// boot before the network or the token endpoint is ready, is not a relink:
/// pairing retries with backoff, the grant stays, and the gateway connects
/// once the token endpoint answers.
#[tokio::test(start_paused = true)]
async fn t3_endpoint_pair_retries_a_token_refresh_that_met_no_answer() {
    Box::pin(bridge_mcp::drive(async {
        let home = tempfile::tempdir().unwrap();
        let started = Instant::now();
        let mock = Mock::bind_at_epoch(EPOCH).await.unwrap();
        mock.enable_endpoint_audience().unwrap();
        let mut owner = registered(&mock, home.path()).await;
        let mut gateway = Gateway::open(&mock).await;
        let settings = paired(home.path(), &mock, &mut gateway, &owner).await;
        settings.close().await;
        gateway.assert_disconnect().await;
        owner.close().await;
        let refused = ("/custom/token".into(), 503, json!({"error":"server_error"}));
        let registration = mock.state.lock().unwrap().fault.replace(refused);
        // The restarted owner holds no endpoint token, so pairing must refresh.
        let mut owner = grant_owner(&mock, home.path(), EPOCH + started.elapsed().as_secs()).await;
        let settings = Settings::open(home.path(), &mock, &gateway, owner.grant.clone()).await;
        let rows = wait_event(home.path(), "endpoint.pair_failed").await;
        let failed: Vec<_> = rows
            .iter()
            .filter(|row| row["event"] == "endpoint.pair_failed")
            .collect();
        assert_eq!(
            failed,
            [&json!({"event":"endpoint.pair_failed","reason":"token_transport","attempt":1,"retry":true})]
        );
        wait_warning(&settings, UNAVAILABLE).await;
        assert_eq!(owner.grant.health_status(), "linked", "the grant stays");
        mock.state.lock().unwrap().fault = registration;
        assert_admitted(&mut gateway).await;
        wait_warning(&settings, CONNECTED).await;
        settings.close().await;
        owner.close().await;
    }))
    .await;
}

/// A fresh token the issuer refuses other than as spent (a `DPoP` proof a
/// skewed clock signed) stops the gateway link but not the endpoint: the
/// grant stays, pairing retries with backoff, and the gateway connects again
/// once the token endpoint accepts.
#[tokio::test(start_paused = true)]
async fn t3_endpoint_link_stopped_on_a_refused_token_pairs_again() {
    Box::pin(bridge_mcp::drive(async {
        let home = tempfile::tempdir().unwrap();
        let mock = Mock::bind_at_epoch(EPOCH).await.unwrap();
        mock.enable_endpoint_audience().unwrap();
        let mut owner = registered(&mock, home.path()).await;
        let mut gateway = Gateway::open(&mock).await;
        let settings = paired(home.path(), &mock, &mut gateway, &owner).await;
        let refused = ("/custom/token".into(), 400, json!({"error":"invalid_dpop_proof"}));
        mock.state.lock().unwrap().fault = Some(refused);
        // 4401 makes the link fetch a fresh token, which the issuer refuses.
        gateway.close(4401).await;
        gateway.assert_disconnect().await;
        let rows = wait_event(home.path(), "endpoint.pair_failed").await;
        let failed: Vec<_> = rows
            .iter()
            .filter(|row| {
                matches!(
                    row["event"].as_str(),
                    Some("endpoint.gateway_failed" | "endpoint.pair_failed")
                )
            })
            .collect();
        assert_eq!(
            failed,
            [
                &json!({"event":"endpoint.gateway_failed","reason":"token_protocol","http_class":null,
                    "http_status":null,"attempt":1,"retry":false}),
                &json!({"event":"endpoint.pair_failed","reason":"unavailable","attempt":1,"retry":true}),
            ]
        );
        wait_warning(&settings, UNAVAILABLE).await;
        assert_eq!(owner.grant.health_status(), "linked", "the grant stays");
        mock.state.lock().unwrap().fault = None;
        assert_admitted(&mut gateway).await;
        wait_warning(&settings, CONNECTED).await;
        assert_eq!(exchanges(&mock).len(), 1, "the installation serves again unchanged");
        settings.close().await;
        owner.close().await;
    }))
    .await;
}
