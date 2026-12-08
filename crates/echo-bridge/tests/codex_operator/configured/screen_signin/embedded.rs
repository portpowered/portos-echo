//! Paired sign-in through the prebuilt bridge and a real embedded generation.
use super::*;
use crate::codex_operator::{
    embedded_signin::{CODE, Issuer},
    fixture::embedded_voice::EmbeddedVoice,
};
use echo_config::LiveMode;
use tokio::net::TcpStream;

#[path = "operator.rs"]
mod operator;

struct EmbeddedJourney {
    voice: EmbeddedVoice,
    issuer: Issuer,
    process: Process,
    client: Client,
    screen: SocketAddr,
    trace: PathBuf,
}

impl EmbeddedJourney {
    async fn start(mode: LiveMode, initially_linked: bool) -> Self {
        Self::configured(mode, initially_linked, None).await
    }

    async fn configured(mode: LiveMode, initially_linked: bool, portos: Option<&str>) -> Self {
        let voice = EmbeddedVoice::new(mode).await;
        if !initially_linked {
            voice.replace_auth(None);
        }
        // These recovery journeys exercise sign-out after initial setup.
        std::fs::write(voice.root().join("setup_complete"), b"1").unwrap();
        restart::add_binary_home(voice.root());
        if let Some(issuer) = portos {
            super::super::restart_v2::configure_portos(voice.root(), issuer);
        }
        let issuer = Issuer::bind().await;
        let process = Self::spawn(&voice, &issuer);
        let trace = voice.root().join("trace");
        let screen = screen_address(&trace, 0).await;
        let client = Client::builder()
            .no_proxy()
            .timeout(OBSERVATION_TIMEOUT)
            .build()
            .unwrap();
        Self {
            voice,
            issuer,
            process,
            client,
            screen,
            trace,
        }
    }

    fn spawn(voice: &EmbeddedVoice, issuer: &Issuer) -> Process {
        let mut command = voice.command();
        issuer.configure_login(&mut command);
        Process::spawn(command.args(["--sim-clock", "--sim-epoch", EPOCH]))
    }

    async fn ready(&mut self) -> TcpStream {
        restart::embedded_ready(&self.voice, &mut self.process).await
    }

    async fn action(&self, action: &Value, token: Option<&str>, origin: Option<&str>) -> StatusCode {
        post_action(&self.client, self.screen, action, token, origin).await
    }

    async fn relink(&self) {
        assert_eq!(
            self.action(&json!({"action":"relink"}), Some("synthetic-screen-pair"), None)
                .await,
            204
        );
    }

    async fn challenge(
        &mut self,
        events: &mut bridge_wire_screen::ScreenEvents,
        muted: bool,
        number: u64,
    ) -> TcpStream {
        self.issuer.issue_code(&mut self.process).await;
        let mut signin = state(events, "open_ai_signin").await;
        attempt_id(&mut signin, number);
        assert_eq!(
            signin,
            json!({"state":"open_ai_signin","attempt_id":format!("attempt-{number}"),"user_code":CODE,
                "verification_uri":self.issuer.verification_uri(),"expires_at_unix":1_800_000_300_u64,"muted":muted})
        );
        assert_eq!(self.health().await["relink_required"], true);
        self.issuer.poll_login(&mut self.process).await
    }

    async fn health(&self) -> Value {
        health_snapshot(&self.trace).await
    }

    fn count(&self, event: &str) -> usize {
        trace(&self.trace).iter().filter(|row| row["event"] == event).count()
    }

    async fn finish(&mut self, code: i32) {
        self.process.finish(code).await;
        let logs = self.process.stderr().await;
        let mut stdout = String::new();
        while let Some(line) = self.process.lines.next_line().await.unwrap() {
            stdout.push_str(&line);
            stdout.push('\n');
        }
        let trace = std::fs::read_to_string(&self.trace).unwrap();
        let uri = self.issuer.verification_uri();
        for capture in [&logs, &stdout, &trace] {
            assert_private(&[capture]);
            assert_eq!(capture.matches(&uri).count(), 0);
            assert_eq!(capture.matches(operator::NEXT_CODE).count(), 0);
            assert_eq!(capture.matches("synthetic-private-provider-error").count(), 0);
        }
        self.issuer.assert_no_extra_requests().await;
    }
}

async fn denied(journey: &EmbeddedJourney) {
    let mut url = Url::parse("http://127.0.0.1/events").unwrap();
    url.set_port(Some(journey.screen.port())).unwrap();
    let response = journey.client.get(url).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(response.bytes().await.unwrap().is_empty());
    for (token, origin, status) in [
        (None, None, StatusCode::UNAUTHORIZED),
        (Some("wrong"), None, StatusCode::UNAUTHORIZED),
        (
            Some("synthetic-screen-pair"),
            Some("http://127.0.0.1:1"),
            StatusCode::FORBIDDEN,
        ),
    ] {
        assert_eq!(journey.action(&json!({"action":"relink"}), token, origin).await, status);
    }
    assert_eq!(journey.count("auth.signin_started"), 0);
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_screen_signin_paired_success_reuses_the_process() {
    let mut journey = EmbeddedJourney::start(LiveMode::Chatgpt, false).await;
    let pid = journey.process.child.id().unwrap();
    let identity = restart::process_identity(pid);
    let mut events = bridge_wire_screen::ScreenEvents::connect(journey.screen.port()).await;
    assert_eq!(
        state(&mut events, "open_ai_relink").await,
        relink_state("Sign in to ChatGPT.", false)
    );
    denied(&journey).await;
    journey.relink().await;
    let poll = journey.challenge(&mut events, false, 1).await;
    journey.voice.assert_owned();
    // Boot supervision counts the signed-out wait as healthy; it is not `bridge.ready`.
    assert!(journey.count("bridge.awaiting_signin") >= 1);
    assert_eq!(journey.count("bridge.ready"), 0);
    let issued = journey.issuer.exchange(poll, &mut journey.process).await;
    let _satellite = journey.ready().await;
    while state(&mut events, "ready").await != json!({"state":"ready","message":"Echo Live ready"}) {}
    assert_eq!(journey.health().await["relink_required"], false);
    assert_eq!(journey.process.child.id(), Some(pid));
    assert_eq!(restart::process_identity(pid), identity);
    drop(events);
    journey.finish(0).await;
    journey.voice.assert_issued_auth(&issued);
    assert_eq!(journey.count("auth.signin_started"), 1);
    assert_eq!(journey.count("auth.signin_completed"), 1);
    assert_eq!(journey.count("bridge.ready"), 1);
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_screen_signin_rejection_keeps_health_latched() {
    let mut journey = EmbeddedJourney::start(LiveMode::Chatgpt, false).await;
    let mut events = bridge_wire_screen::ScreenEvents::connect(journey.screen.port()).await;
    assert_eq!(
        state(&mut events, "open_ai_relink").await,
        relink_state("Sign in to ChatGPT.", false)
    );
    journey.relink().await;
    let poll = journey.challenge(&mut events, false, 1).await;
    journey.issuer.refuse(poll).await;
    let rejected = relink_state("ChatGPT sign-in was rejected. Sign in to try again.", false);
    while state(&mut events, "open_ai_relink").await != rejected {}
    assert_eq!(journey.health().await["relink_required"], true);
    drop(events);
    journey.finish(1).await;
    journey.voice.assert_auth(None);
    assert_eq!(journey.count("bridge.ready"), 0);
    assert_eq!(journey.count("auth.signin_started"), 1);
    assert_eq!(journey.count("auth.signin_failed"), 1);
    let rows = trace(&journey.trace);
    let receipt = rows.iter().find(|row| row["event"] == "auth.signin_failed").unwrap();
    assert_eq!(receipt["reason"], "authorization");
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_screen_signin_respects_mode_and_preserves_microphone_privacy() {
    for mode in [LiveMode::Chatgpt, LiveMode::ApiKey] {
        let mut journey = EmbeddedJourney::start(mode, true).await;
        let mut satellite = journey.ready().await;
        let mut events = bridge_wire_screen::ScreenEvents::connect(journey.screen.port()).await;
        let ready = json!({"state":"ready","message":"Echo Live ready"});
        assert_eq!(state(&mut events, "ready").await, ready);
        journey.relink().await;
        assert_eq!(state(&mut events, "ready").await, ready);
        assert_eq!(journey.count("auth.signin_started"), 0);
        if mode == LiveMode::ApiKey {
            drop(events);
            journey.finish(0).await;
            journey.voice.assert_released();
            continue;
        }
        bridge_short::send(&mut satellite, "hassmic-mute", json!({"muted":true})).await;
        assert_eq!(state(&mut events, "muted").await, json!({"state":"muted"}));
        let response = journey
            .client
            .post(settings_runtime_url(journey.screen, "/settings/v2/openai"))
            .json(&json!({"version":2,"operation":"unlink","confirm":true}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        assert_eq!(
            state(&mut events, "open_ai_relink").await,
            relink_state("Sign in to ChatGPT.", true)
        );
        journey.relink().await;
        let poll = journey.challenge(&mut events, true, 2).await;
        assert_eq!(
            journey
                .action(
                    &json!({"action":"approve","id":"stale"}),
                    Some("synthetic-screen-pair"),
                    None
                )
                .await,
            204
        );
        let issued = journey.issuer.exchange(poll, &mut journey.process).await;
        let mut recovered = journey.ready().await;
        assert_muted_readmission(&mut recovered, &journey, &mut events, &ready).await;
        drop(events);
        journey.finish(0).await;
        journey.voice.assert_issued_auth(&issued);
        assert_eq!(journey.count("auth.signin_started"), 1);
        assert_eq!(journey.count("auth.signin_completed"), 1);
    }
}

async fn assert_muted_readmission(
    recovered: &mut TcpStream,
    journey: &EmbeddedJourney,
    events: &mut bridge_wire_screen::ScreenEvents,
    ready: &Value,
) {
    assert_eq!(state(events, "muted").await, json!({"state":"muted"}));
    assert_eq!(journey.health().await["relink_required"], false);
    bridge_short::send(
        recovered,
        "run-pipeline",
        json!({"start_stage":"asr","end_stage":"tts","restart_on_end":false,"wake_word_name":"synthetic"}),
    )
    .await;
    bridge_short::send(recovered, "hassmic-mute", json!({"muted":false})).await;
    assert_eq!(&state(events, "ready").await, ready);
    assert_eq!(journey.count("run.started"), 0);
}
