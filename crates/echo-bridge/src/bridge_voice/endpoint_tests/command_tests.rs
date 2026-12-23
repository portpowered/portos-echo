use super::*;
use echo_contracts::endpoint::{CAPABILITY_PREFIX, wire};
use echo_mcp_auth::mock::{OTHER_DEVICE, Request as HttpRequest};
use portos_device::KEEPALIVE;
use tokio_tungstenite::tungstenite::Message;

#[path = "command_tests/reminders.rs"]
mod reminders;

#[tokio::test(start_paused = true)]
async fn t3_endpoint_command_replies_are_correlated_and_deduplicated_across_reconnect() {
    bridge_mcp::drive(async {
        let home = tempfile::tempdir().unwrap();
        let mock = Mock::bind_at_epoch(EPOCH).await.unwrap();
        mock.enable_endpoint_audience().unwrap();
        let mut grant = registered(&mock, home.path()).await;
        let mut gateway = Gateway::open(&mock).await;
        let settings = Settings::open(home.path(), &mock, &gateway, grant.grant.clone()).await;
        settings.save(true, "Hall Echo").await;
        gateway.assert_upgrade(CLAIMED).await;
        assert_installed(home.path(), &mock).await;

        let start = command(
            "start-session",
            "first",
            DEVICE,
            &json!({"reason":"synthetic","initialText":"hello"}),
        );
        let opened = Instant::now();
        send(&gateway, &start).await;
        assert_reply(&mock, "first", "NOT_READY").await;
        assert!(opened.elapsed() <= Duration::from_secs(1));
        assert_invalid_routing(&gateway, &mock).await;

        gateway.frames.send(Message::Close(None)).await.unwrap();
        gateway.assert_disconnect().await;
        setup_tests::wait_warning(&settings, "Connecting this Echo to Port OS.").await;
        advance(Duration::from_secs(2)).await;
        gateway.assert_upgrade(CLAIMED).await;
        send(&gateway, &start).await;
        assert_unsupported_command(&gateway, &mock).await;
        assert_unlinked_speaker(&gateway, &mock, home.path()).await;
        assert_unknown_end(&gateway, &mock).await;
        assert_cycle(&mut gateway, &mock).await;

        settings.close().await;
        gateway.assert_disconnect().await;
        assert_gateway_closes(
            home.path(),
            &[
                (None, "reconnect", "server_other_close"),
                (Some(4000), "reconnect", "server_cycle"),
            ],
        );
        grant.close().await;
        assert_unique_replies(&mock);
        assert_no_refusals(&mock);
    })
    .await;
}

/// T3: a mic-only start on a Wyoming peer without correlated capture is not
/// supported, rather than the transient `NOT_READY` agents read as offline.
#[tokio::test(start_paused = true)]
async fn t3_endpoint_mic_start_without_remote_capture_is_not_supported() {
    tokio::task::LocalSet::new()
        .run_until(Box::pin(bridge_mcp::drive(async {
            let home = tempfile::tempdir().unwrap();
            let mock = Mock::bind_at_epoch(EPOCH).await.unwrap();
            mock.enable_endpoint_audience().unwrap();
            let mut grant = registered(&mock, home.path()).await;
            let mut gateway = Gateway::open(&mock).await;
            let link = echo_link::fake::FakeConnector::new(echo_link::fake::Observer::default());
            let (settings, _app, ready, _) =
                voice_tests::fixture_with_link(home.path(), &mock, &gateway, grant.grant.clone(), link, None, false)
                    .await;
            ready.notified().await;
            settings.save(true, "Hall Echo").await;
            gateway.assert_upgrade(CLAIMED).await;
            let opened = Instant::now();
            let start = command("start-session", "mic-only", DEVICE, &json!({"reason":"synthetic"}));
            send(&gateway, &start).await;
            assert_reply(&mock, "mic-only", "NOT_SUPPORTED").await;
            assert!(opened.elapsed() < Duration::from_secs(1));
            assert_no_refusals(&mock);
            settings.close().await;
            gateway.assert_disconnect().await;
            grant.close().await;
        })))
        .await;
}

/// Close 4000 ends the connection's hour: reconnect at once. The token
/// refreshes only when it is near expiry, and this one is not.
async fn assert_cycle(gateway: &mut Gateway, mock: &Mock) {
    let before = refreshes(mock);
    gateway.cycle().await;
    gateway.assert_disconnect().await;
    let closed = Instant::now();
    gateway.assert_upgrade(CLAIMED).await;
    assert!(
        closed.elapsed() < Duration::from_millis(100),
        "a cycle reconnects at once"
    );
    assert_eq!(refreshes(mock), before);
    send(
        gateway,
        &command("end-session", "cycled", DEVICE, &json!({"sessionId":"missing"})),
    )
    .await;
    let reply = assert_reply(mock, "cycled", "NOT_FOUND").await;
    assert_eq!(reply.headers["authorization"], format!("Bearer {CLAIMED}"));
}

#[tokio::test(start_paused = true)]
async fn t3_endpoint_keepalive_and_gateway_close_codes() {
    bridge_mcp::drive(async {
        let home = tempfile::tempdir().unwrap();
        let mock = Mock::bind_at_epoch(EPOCH).await.unwrap();
        mock.enable_endpoint_audience().unwrap();
        let mut grant = registered(&mock, home.path()).await;
        let mut gateway = Gateway::open(&mock).await;
        let settings = Settings::open(home.path(), &mock, &gateway, grant.grant.clone()).await;
        settings.save(true, "Hall Echo").await;
        gateway.assert_upgrade(CLAIMED).await;
        let connected = Instant::now();
        setup_tests::wait_warning(&settings, "This Echo is connected to Port OS.").await;
        assert_eq!(setup_tests::state_reports(&mock, 1).await, [Some(202)]);
        assert_keepalive(&gateway, &mock, connected).await;
        assert_gateway_closes(home.path(), &[]);

        // 4503 RETRY: back off, then the same token without a refresh.
        let refreshed = refreshes(&mock);
        gateway.close(4503).await;
        gateway.assert_disconnect().await;
        settle(Duration::from_millis(900)).await;
        assert!(gateway.received.try_recv().is_err(), "4503 backs off");
        settle(Duration::from_secs(1)).await;
        gateway.assert_upgrade(CLAIMED).await;
        assert_eq!(refreshes(&mock), refreshed);

        // 4403: one retry with a refreshed token, then stop.
        gateway.close(4403).await;
        gateway.assert_disconnect().await;
        settle(Duration::from_secs(5)).await;
        gateway.assert_upgrade("endpoint-access-5").await;
        assert_eq!(refreshes(&mock), refreshed + 1);
        gateway.close(4403).await;
        gateway.assert_disconnect().await;
        assert_gateway_pairs_again(&settings, &mut gateway, home.path()).await;
        assert_eq!(refreshes(&mock), refreshed + 1);

        settings.close().await;
        assert_gateway_closes(
            home.path(),
            &[
                (Some(4503), "reconnect", "server_retry"),
                (Some(4403), "reconnect", "server_forbidden"),
                (Some(4403), "stop", "server_forbidden"),
            ],
        );
        grant.close().await;
        assert_no_refusals(&mock);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn t3_endpoint_gateway_stop_origin_unauthorized() {
    bridge_mcp::drive(async {
        let home = tempfile::tempdir().unwrap();
        let mock = Mock::bind_at_epoch(EPOCH).await.unwrap();
        mock.enable_endpoint_audience().unwrap();
        let mut grant = registered(&mock, home.path()).await;
        let mut gateway = Gateway::open(&mock).await;
        let settings = Settings::open(home.path(), &mock, &gateway, grant.grant.clone()).await;
        settings.save(true, "Hall Echo").await;
        gateway.assert_upgrade(CLAIMED).await;
        let initial = refreshes(&mock);
        for token in ["endpoint-access-5", "endpoint-access-6"] {
            gateway.close(4401).await;
            gateway.assert_disconnect().await;
            settle(Duration::from_secs(5)).await;
            gateway.assert_upgrade(token).await;
        }
        gateway.close(4401).await;
        gateway.assert_disconnect().await;
        assert_gateway_pairs_again(&settings, &mut gateway, home.path()).await;
        assert_eq!(refreshes(&mock), initial + 2);
        assert_gateway_closes(
            home.path(),
            &[
                (Some(4401), "reconnect", "server_unauthorized"),
                (Some(4401), "reconnect", "server_unauthorized"),
                (Some(4401), "stop", "server_unauthorized"),
            ],
        );
        settings.close().await;
        grant.close().await;
        assert_no_refusals(&mock);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn t3_endpoint_gateway_stop_origin_transport_loss_and_replacement() {
    bridge_mcp::drive(async {
        let home = tempfile::tempdir().unwrap();
        let mock = Mock::bind_at_epoch(EPOCH).await.unwrap();
        mock.enable_endpoint_audience().unwrap();
        let mut grant = registered(&mock, home.path()).await;
        let mut gateway = Gateway::open(&mock).await;
        let settings = Settings::open(home.path(), &mock, &gateway, grant.grant.clone()).await;
        settings.save(true, "Hall Echo").await;
        gateway.assert_upgrade(CLAIMED).await;
        assert_cycle(&mut gateway, &mock).await;

        let initial = refreshes(&mock);
        gateway.drop_connection();
        gateway.assert_disconnect().await;
        setup_tests::wait_warning(&settings, "Connecting this Echo to Port OS.").await;
        settle(Duration::from_secs(2)).await;
        gateway.assert_upgrade(CLAIMED).await;
        assert_unknown_end(&gateway, &mock).await;

        gateway.close(4409).await;
        gateway.assert_disconnect().await;
        assert_gateway_pairs_again(&settings, &mut gateway, home.path()).await;
        assert_eq!(refreshes(&mock), initial);
        assert_gateway_closes(
            home.path(),
            &[
                (Some(4000), "reconnect", "server_cycle"),
                (None, "reconnect", "transport_ended"),
                (Some(4409), "stop", "server_replaced"),
            ],
        );
        settings.close().await;
        grant.close().await;
        assert_no_refusals(&mock);
    })
    .await;
}

/// The link stopped for good, but the endpoint does not: Settings shows it
/// unavailable, pairing traces the stop, and after the first exchange backoff
/// (1 s) it pairs again and upgrades. The running grant owner keeps its
/// claimed endpoint token, so pairing again refreshes nothing.
async fn assert_gateway_pairs_again(settings: &Settings, gateway: &mut Gateway, home: &Path) {
    setup_tests::wait_warning(settings, UNAVAILABLE).await;
    settle(Duration::from_secs(5)).await;
    let event = gateway.received.try_recv();
    assert!(
        matches!(&event, Ok(gateway_test_peer::GatewayEvent::Upgrade(_, _, false))),
        "no upgrade within 5 s of the stop: {event:?}"
    );
    let rows = setup_tests::lifecycle(home);
    let failed: Vec<_> = rows
        .iter()
        .filter(|row| row["event"] == "endpoint.pair_failed")
        .collect();
    assert_eq!(
        failed,
        [&json!({"event":"endpoint.pair_failed","reason":"unavailable","attempt":1,"retry":true})]
    );
}

fn assert_gateway_closes(home: &Path, expected: &[(Option<u16>, &str, &str)]) {
    let rows: Vec<_> = setup_tests::lifecycle(home)
        .into_iter()
        .filter(|row| row["event"] == "endpoint.gateway_closed")
        .collect();
    let expected: Vec<_> = expected.iter().map(|(code, next, reason)| {
        json!({"event":"endpoint.gateway_closed","close_code":code,"next":next,"reason":reason})
    }).collect();
    assert_eq!(rows, expected);
}

/// The device sends the text `ping` every 45 s from the upgrade at
/// `connected`; the `pong` is no command.
async fn assert_keepalive(gateway: &Gateway, mock: &Mock, connected: Instant) {
    let pings = || gateway.pings.lock().unwrap().clone();
    while pings().len() < 2 {
        assert!(connected.elapsed() < Duration::from_secs(100), "keepalive pings");
        advance(Duration::from_millis(10)).await;
    }
    let pings = pings();
    let first = pings[0].duration_since(connected);
    let gap = pings[1].duration_since(pings[0]);
    assert!(
        first >= KEEPALIVE && first < KEEPALIVE + Duration::from_secs(1),
        "{first:?}"
    );
    assert!(gap >= KEEPALIVE && gap < KEEPALIVE + Duration::from_secs(1), "{gap:?}");
    send(
        gateway,
        &command("end-session", "after-pong", DEVICE, &json!({"sessionId":"missing"})),
    )
    .await;
    assert_reply(mock, "after-pong", "NOT_FOUND").await;
    assert_eq!(receipts(mock).len(), 1, "a pong is never answered as a command");
}

/// Advance fake time in small steps so socket work keeps up with it.
async fn settle(span: Duration) {
    let until = Instant::now() + span;
    while Instant::now() < until {
        advance(Duration::from_millis(10)).await;
    }
}

fn refreshes(mock: &Mock) -> usize {
    mock.state
        .lock()
        .unwrap()
        .requests
        .iter()
        .filter(|request| {
            request
                .form
                .get("grant_type")
                .is_some_and(|grant| grant == "refresh_token")
        })
        .count()
}

async fn assert_invalid_routing(gateway: &Gateway, mock: &Mock) {
    send(
        gateway,
        &command("start-session", "wrong", OTHER_DEVICE, &json!({"reason":"synthetic"})),
    )
    .await;
    send(gateway, &command("end-session", "invalid", DEVICE, &json!([]))).await;
    assert_reply(mock, "invalid", "INVALID_REQUEST").await;
}

async fn assert_unsupported_command(gateway: &Gateway, mock: &Mock) {
    send(gateway, &command("future", "unknown", DEVICE, &json!({}))).await;
    assert_reply(mock, "unknown", "UNSUPPORTED_COMMAND").await;
}

/// Without a voice session's speaker link a control reaches no device: it is
/// traced as dropped and acked at once with the transient `NOT_READY`.
async fn assert_unlinked_speaker(gateway: &Gateway, mock: &Mock, home: &Path) {
    let sent = Instant::now();
    send(gateway, &command("set-mute", "unlinked", DEVICE, &json!({"mute":true}))).await;
    assert_reply(mock, "unlinked", "NOT_READY").await;
    assert!(
        sent.elapsed() < Duration::from_secs(1),
        "a refusal does not wait to settle"
    );
    let rows = setup_tests::wait_event(home, "endpoint.speaker_ack").await;
    let ack: Vec<_> = rows
        .iter()
        .filter(|row| row["event"] == "endpoint.speaker_ack")
        .map(|row| (row["outcome"].clone(), row["code"].clone(), row["http_status"].clone()))
        .collect();
    assert_eq!(ack, [(json!("answered"), json!("NOT_READY"), Value::Null)]);
    let dropped: Vec<_> = rows
        .iter()
        .filter(|row| row["event"] == "endpoint.speaker_dropped")
        .collect();
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0]["reason"], "no_speaker_link");
    assert!(
        rows.iter().any(|row| {
            row["event"] == "endpoint.command" && row["name"] == "set-mute" && row["code"] == "NOT_READY"
        })
    );
}

async fn assert_unknown_end(gateway: &Gateway, mock: &Mock) {
    send(
        gateway,
        &command("end-session", "last", DEVICE, &json!({"sessionId":"missing"})),
    )
    .await;
    assert_reply(mock, "last", "NOT_FOUND").await;
}

fn assert_unique_replies(mock: &Mock) {
    let mut ids: Vec<_> = receipts(mock)
        .into_iter()
        .map(|request| {
            request.json.unwrap()["context"]["correlationToken"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    ids.sort_unstable();
    assert_eq!(ids, ["cycled", "first", "invalid", "last", "unknown", "unlinked"]);
}

/// One live gateway frame. The interface follows the command name.
pub(super) fn command(name: &str, id: &str, device_id: &str, body: &Value) -> Value {
    let interface = match name {
        "set-volume" | "adjust-volume" | "set-mute" => "speaker",
        "get-snapshot" => "snapshot",
        "list-reminders" | "create-reminder" | "update-reminder" | "delete-reminder" => "reminders-provider",
        _ => "assistant-session",
    };
    json!({
        "header":{"namespace":format!("{CAPABILITY_PREFIX}{interface}"),"name":name,"version":"1.0","id":id},
        "body":body,
        "context":{"deviceId":device_id,"sentAt":"2026-11-21T00:00:00Z"}
    })
}

/// Send one command frame once the route is declared, as Port OS would.
pub(super) async fn send(gateway: &Gateway, frame: &Value) {
    gateway.declared().await;
    gateway.frames.send(Message::text(frame.to_string())).await.unwrap();
}

/// The one `error-dispatch` answering `id` refused it with `code` and no message.
pub(super) async fn assert_reply(mock: &Mock, id: &str, code: &str) -> HttpRequest {
    let reply = loop {
        if let Some(reply) = receipts(mock).into_iter().find(|request| {
            request
                .json
                .as_ref()
                .is_some_and(|body| body["context"]["correlationToken"] == id)
        }) {
            break reply;
        }
        tokio::task::yield_now().await;
    };
    assert!(
        reply.headers["authorization"].starts_with("Bearer endpoint-access-"),
        "REST uses the endpoint audience"
    );
    assert!(!reply.headers.contains_key("dpop"));
    assert!(reply.headers.contains_key("idempotency-key"));
    let (kind, family, message) = wire::dispatch(code);
    let namespace = format!("{CAPABILITY_PREFIX}control-routes-provider");
    assert_eq!(
        reply.json.clone().unwrap(),
        json!({
            "header":{"namespace":namespace,"name":"error-dispatch","version":"1.0"},
            "target":{"type":"ROUTE","value":DEVICE},
            "context":{"correlationToken":id},
            "payload":{"error":{"type":kind,"family":family,"code":code,"message":message}}
        })
    );
    reply
}

pub(super) fn receipts(mock: &Mock) -> Vec<HttpRequest> {
    mock.state
        .lock()
        .unwrap()
        .requests
        .iter()
        .filter(|request| {
            request.path == "/messages"
                && request
                    .json
                    .as_ref()
                    .is_some_and(|body| body["context"]["correlationToken"].is_string())
        })
        .cloned()
        .collect()
}

/// The first report (as [`super::projected`] reads a message) whose value at
/// `pointer` is `expected`.
pub(super) async fn message(mock: &Mock, pointer: &str, expected: &Value) -> Value {
    loop {
        if let Some(body) = mock
            .state
            .lock()
            .unwrap()
            .requests
            .iter()
            .filter(|request| request.path == "/messages")
            .filter_map(|request| request.json.as_ref())
            .find(|body| super::projected(body).pointer(pointer) == Some(expected))
        {
            assert_eq!(body["target"]["value"], DEVICE);
            return super::projected(body);
        }
        tokio::task::yield_now().await;
    }
}
