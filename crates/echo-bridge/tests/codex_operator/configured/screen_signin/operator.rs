//! Configured binary witness for the shared paired and operator account slot.
use super::*;
use echo_mcp_auth::mock::Mock;

pub(super) const NEXT_CODE: &str = "NEXT-CODE";

const START: &str = "openai_signin_start";
const STATUS: &str = "openai_signin_status";
const EXPIRED: &str = "ChatGPT sign-in code expired. Relink for a new code.";
const CANCELLED: &str = "ChatGPT sign-in cancelled. Relink for a new code.";

impl EmbeddedJourney {
    async fn operator_url(&self) -> Url {
        let port = tokio::time::timeout(OBSERVATION_TIMEOUT, async {
            loop {
                if let Some(row) = trace(&self.trace)
                    .iter()
                    .find(|row| row["event"] == "mcp.operator.listening")
                {
                    let address: SocketAddr = row["address"].as_str().unwrap().parse().unwrap();
                    assert_eq!(address.ip(), std::net::Ipv4Addr::LOCALHOST);
                    break address.port();
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let mut url = Url::parse("http://127.0.0.1/operator/mcp").unwrap();
        url.set_port(Some(port)).unwrap();
        url
    }

    async fn operator(&self, operation: &str, expected: u16) -> Value {
        let receipt = self
            .operator_request(operation)
            .await
            .bearer_auth("synthetic-screen-pair")
            .send()
            .await
            .unwrap();
        assert_eq!(receipt.status(), expected);
        assert_eq!(receipt.headers()["cache-control"], "no-store");
        let bytes = receipt.bytes().await.unwrap();
        if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        }
    }

    async fn operator_request(&self, operation: &str) -> reqwest::RequestBuilder {
        self.client
            .post(self.operator_url().await)
            .json(&json!({"operation":operation}))
    }

    async fn screen_action(&self, action: &str, attempt: &str) {
        assert_eq!(
            self.action(
                &json!({"action":action,"attempt_id":attempt}),
                Some("synthetic-screen-pair"),
                None
            )
            .await,
            204
        );
    }

    async fn advance(&mut self, milliseconds: u64) {
        let receipt = self
            .process
            .command(&json!({"action":"advance_clock","milliseconds":milliseconds}).to_string())
            .await;
        assert_private(&[&receipt]);
        assert_eq!(
            serde_json::from_str::<Value>(&receipt).unwrap(),
            json!({
                "event":"bridge.clock_advanced", "milliseconds":milliseconds
            })
        );
    }

    async fn events(&self) -> bridge_wire_screen::ScreenEvents {
        bridge_wire_screen::ScreenEvents::connect(self.screen.port()).await
    }
}

fn displayed(journey: &EmbeddedJourney, number: u64, expiry: u64, code: &str) -> Value {
    json!({
        "state":"open_ai_signin","attempt_id":format!("attempt-{number}"),"user_code":code,
        "verification_uri":journey.issuer.verification_uri(),"expires_at_unix":expiry,"muted":false
    })
}

async fn issue_challenge(
    journey: &mut EmbeddedJourney,
    events: &mut bridge_wire_screen::ScreenEvents,
    number: u64,
    expiry: u64,
    code: &str,
) -> (String, TcpStream) {
    journey.issuer.issue_named_code(&mut journey.process, code).await;
    let id = expect_challenge(journey, events, number, expiry, code).await;
    let poll = journey.issuer.poll_named_login(&mut journey.process, code).await;
    (id, poll)
}

async fn expect_challenge(
    journey: &EmbeddedJourney,
    events: &mut bridge_wire_screen::ScreenEvents,
    number: u64,
    expiry: u64,
    code: &str,
) -> String {
    let mut signin = state(events, "open_ai_signin").await;
    let id = attempt_id(&mut signin, number);
    assert_eq!(signin, displayed(journey, number, expiry, code));
    let (code, uri) = (&signin["user_code"], &signin["verification_uri"]);
    assert_eq!(
        journey.operator(STATUS, 200).await,
        json!({
            "state":"pending","user_code":code,"verification_uri":uri,"expires_at_unix":expiry
        })
    );
    let health = journey.health().await.to_string();
    assert_private(&[&health]);
    assert!(!health.contains(NEXT_CODE));
    assert!(!health.contains(&journey.issuer.verification_uri()));
    id
}

async fn terminal(events: &mut bridge_wire_screen::ScreenEvents, message: &str) {
    let expected = relink_state(message, false);
    while state(events, "open_ai_relink").await != expected {}
}

async fn deny_operator(journey: &EmbeddedJourney) {
    for operation in [START, STATUS] {
        let bad = journey
            .operator_request(operation)
            .await
            .bearer_auth("wrong")
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), 401);
        assert!(bad.bytes().await.unwrap().is_empty());
        let origin = journey
            .operator_request(operation)
            .await
            .bearer_auth("synthetic-screen-pair")
            .header("origin", "http://127.0.0.1")
            .send()
            .await
            .unwrap();
        assert_eq!(origin.status(), 403);
        assert!(origin.bytes().await.unwrap().is_empty());
    }
}

#[tokio::test]
#[ignore = "T3 uses a prebuilt embedded bridge and IPv4 operator HTTP"]
async fn t3_embedded_voice_screen_signin_operator_starts_and_readmits() {
    let mock = Mock::bind().await.unwrap();
    let mut journey = EmbeddedJourney::configured(LiveMode::Chatgpt, false, Some(&mock.base)).await;
    let mut events = journey.events().await;
    terminal(&mut events, "Relink to sign in to ChatGPT.").await;
    deny_operator(&journey).await;
    assert_eq!(journey.count("auth.signin_started"), 0);
    assert_eq!(journey.operator(STATUS, 200).await, json!({"state":"relink_required"}));
    let pid = journey.process.child.id().unwrap();
    let identity = restart::process_identity(pid);
    assert_eq!(journey.operator(START, 202).await, json!({"outcome":"accepted"}));
    let (_, poll) = issue_challenge(&mut journey, &mut events, 1, 1_800_000_300, CODE).await;
    deny_operator(&journey).await;
    assert_eq!(journey.operator(START, 409).await, Value::Null);
    assert_eq!(journey.count("auth.signin_started"), 1);
    let issued = journey.issuer.exchange(poll, &mut journey.process).await;
    let _satellite = journey.ready().await;
    assert_eq!(journey.process.child.id(), Some(pid));
    assert_eq!(restart::process_identity(pid), identity);
    assert_eq!(journey.health().await["relink_required"], false);
    assert_eq!(journey.operator(STATUS, 200).await, json!({"state":"ready"}));
    assert_eq!(journey.operator(START, 409).await, Value::Null);
    assert_eq!(journey.count("auth.signin_started"), 1);
    drop(events);
    journey.finish(0).await;
    journey.voice.assert_issued_auth(&issued);
    assert_trace(
        &journey,
        &[("auth.signin_started", None), ("auth.signin_completed", None)],
    );
    report(
        "Operator 202, denied 401/403, JSON no-store and exact paired parity; one RPC, same PID ready, healthy start 409",
    );
}

#[tokio::test]
#[ignore = "T3 uses a prebuilt embedded bridge and IPv4 operator HTTP"]
async fn t3_embedded_voice_screen_signin_operator_expiry_renew_cancel_and_shutdown() {
    let mock = Mock::bind().await.unwrap();
    let mut journey = EmbeddedJourney::configured(LiveMode::Chatgpt, false, Some(&mock.base)).await;
    let mut events = journey.events().await;
    terminal(&mut events, "Relink to sign in to ChatGPT.").await;
    compete(&journey).await;
    let (first, first_poll) = issue_challenge(&mut journey, &mut events, 1, 1_800_000_300, CODE).await;
    assert_eq!(journey.count("auth.signin_started"), 1);
    journey.advance(60_000).await;
    journey.screen_action("renew_open_ai_signin", &first).await;
    let (second, second_poll) = issue_challenge(&mut journey, &mut events, 2, 1_800_000_360, NEXT_CODE).await;
    assert_poll_closed(first_poll).await;
    journey.voice.assert_owned();
    journey.screen_action("cancel_open_ai_signin", &first).await;
    let replayed = expect_challenge(&journey, &mut journey.events().await, 2, 1_800_000_360, NEXT_CODE).await;
    assert_eq!(replayed, second);
    journey.advance(300_000).await;
    terminal(&mut events, EXPIRED).await;
    assert_poll_closed(second_poll).await;
    journey.voice.assert_auth(None);
    assert_eq!(journey.operator(STATUS, 200).await, json!({"state":"relink_required"}));
    journey.screen_action("renew_open_ai_signin", &second).await;
    assert_eq!(journey.count("auth.signin_started"), 2);
    assert_eq!(journey.operator(START, 202).await, json!({"outcome":"accepted"}));
    let (third, third_poll) = issue_challenge(&mut journey, &mut events, 3, 1_800_000_660, CODE).await;
    journey.screen_action("cancel_open_ai_signin", &third).await;
    terminal(&mut events, CANCELLED).await;
    assert_poll_closed(third_poll).await;
    journey.voice.assert_auth(None);
    assert_eq!(
        state(&mut journey.events().await, "open_ai_relink").await,
        relink_state(CANCELLED, false)
    );
    assert_eq!(journey.operator(STATUS, 200).await, json!({"state":"relink_required"}));
    assert_eq!(journey.health().await["relink_required"], true);
    shutdown_and_restart(journey, events, [first, second, third]).await;
    report(
        "One competing start; renewed code and expiry match; stale cancel ignored; 300000 ms expiry; retry 202; cancelled poll closed; prior-process attempt IDs ignored; no code or URL in trace/stdout/stderr",
    );
}

async fn assert_poll_closed(mut poll: TcpStream) {
    let result = tokio::time::timeout(OBSERVATION_TIMEOUT, poll.read(&mut [0]))
        .await
        .expect("issuer poll still open after generation retirement");
    match result {
        Ok(bytes) => assert_eq!(bytes, 0),
        Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset),
    }
}

async fn compete(journey: &EmbeddedJourney) {
    let call = journey
        .operator_request(START)
        .await
        .bearer_auth("synthetic-screen-pair");
    let settings = journey
        .client
        .post(settings_runtime_url(journey.screen, "/settings/v2/openai"))
        .json(&json!({"version":2,"operation":"link"}));
    let (operator, (), settings) = tokio::join!(call.send(), journey.relink(), settings.send());
    let states = [operator.unwrap().status(), settings.unwrap().status()];
    assert!(states.iter().all(|status| matches!(status.as_u16(), 202 | 409)));
    assert_ne!(states, [StatusCode::ACCEPTED; 2]);
}

async fn shutdown_and_restart(
    mut journey: EmbeddedJourney,
    mut events: bridge_wire_screen::ScreenEvents,
    prior: [String; 3],
) {
    journey.relink().await;
    let (fourth, poll) = issue_challenge(&mut journey, &mut events, 4, 1_800_000_660, CODE).await;
    let operator = journey.operator_url().await;
    drop(events);
    journey.finish(1).await;
    assert_poll_closed(poll).await;
    journey.voice.assert_auth(None);
    assert_trace(
        &journey,
        &[
            ("auth.signin_started", None),
            ("auth.signin_failed", Some("cancelled")),
            ("auth.signin_started", None),
            ("auth.signin_expired", None),
            ("auth.signin_started", None),
            ("auth.signin_failed", Some("cancelled")),
            ("auth.signin_started", None),
            ("auth.signin_failed", Some("cancelled")),
        ],
    );
    assert!(TcpStream::connect(("127.0.0.1", journey.screen.port())).await.is_err());
    assert!(
        TcpStream::connect(("127.0.0.1", operator.port().unwrap()))
            .await
            .is_err()
    );
    let login_count = journey.count("auth.signin_started");
    journey.process = EmbeddedJourney::spawn(&journey.voice, &journey.issuer);
    journey.screen = screen_address(&journey.trace, 1).await;
    prior_attempts_are_ignored(journey, prior.iter().chain([&fourth]), login_count).await;
}

/// A fresh process must not honour Cancel or Renew for any attempt the previous process issued.
async fn prior_attempts_are_ignored<'a>(
    mut journey: EmbeddedJourney,
    prior: impl Iterator<Item = &'a String>,
    login_count: usize,
) {
    let mut reconnected = journey.events().await;
    terminal(&mut reconnected, "Relink to sign in to ChatGPT.").await;
    assert_eq!(journey.count("auth.signin_started"), login_count);
    journey.relink().await;
    journey.issuer.issue_code(&mut journey.process).await;
    let fresh = restarted_challenge(&journey, &mut reconnected).await;
    let poll = journey.issuer.poll_login(&mut journey.process).await;
    send_stale(&journey, prior, &fresh).await;
    assert_fresh_challenge(&journey, &fresh, login_count + 1).await;
    journey.screen_action("cancel_open_ai_signin", &fresh).await;
    terminal(&mut reconnected, CANCELLED).await;
    drop(reconnected);
    journey.finish(1).await;
    assert_poll_closed(poll).await;
    journey.voice.assert_auth(None);
}

async fn assert_fresh_challenge(journey: &EmbeddedJourney, fresh: &str, login_count: usize) {
    assert_eq!(restarted_challenge(journey, &mut journey.events().await).await, fresh);
    assert_eq!(journey.count("auth.signin_started"), login_count);
}

async fn send_stale<'a>(journey: &EmbeddedJourney, prior: impl Iterator<Item = &'a String>, fresh: &str) {
    for stale in prior {
        assert_ne!(stale, fresh);
        journey.screen_action("cancel_open_ai_signin", stale).await;
        journey.screen_action("renew_open_ai_signin", stale).await;
    }
}

/// The trace keeps the first process's health and operator rows, so check the screen only.
async fn restarted_challenge(journey: &EmbeddedJourney, events: &mut bridge_wire_screen::ScreenEvents) -> String {
    let mut signin = state(events, "open_ai_signin").await;
    let id = attempt_id(&mut signin, 1);
    assert_eq!(signin, displayed(journey, 1, 1_800_000_300, CODE));
    id
}

#[tokio::test]
#[ignore = "T3 uses a prebuilt embedded bridge and IPv4 operator HTTP"]
async fn t3_embedded_voice_screen_signin_operator_refuses_healthy_and_api_key_modes() {
    let mock = Mock::bind().await.unwrap();
    for (mode, expected) in [(LiveMode::Chatgpt, "ready"), (LiveMode::ApiKey, "unavailable")] {
        let mut journey = EmbeddedJourney::configured(mode, true, Some(&mock.base)).await;
        let _satellite = journey.ready().await;
        assert_eq!(journey.health().await["mcp"], "unlinked");
        let mut events = journey.events().await;
        journey.relink().await;
        assert_eq!(
            state(&mut events, "ready").await,
            json!({"state":"ready","message":"Echo Live ready"})
        );
        assert_eq!(journey.operator(STATUS, 200).await, json!({"state":expected}));
        assert_eq!(journey.operator(START, 409).await, Value::Null);
        assert_eq!(journey.count("auth.signin_started"), 0);
        drop(events);
        journey.finish(0).await;
        journey.voice.assert_released();
        assert_trace(&journey, &[]);
    }
    report(
        "Ready ChatGPT with Port OS unlinked and API-key mode both return 409; neither starts ChatGPT device-code sign-in",
    );
}

fn assert_trace(journey: &EmbeddedJourney, expected: &[(&str, Option<&str>)]) {
    let rows = trace(&journey.trace);
    let auth: Vec<_> = rows
        .iter()
        .filter_map(|row| {
            let event = row["event"].as_str()?;
            event
                .starts_with("auth.signin_")
                .then(|| (event, row["reason"].as_str()))
        })
        .collect();
    assert_eq!(auth, expected);
}

fn report(message: &str) {
    writeln!(std::io::stdout().lock(), "{message}").unwrap();
}
