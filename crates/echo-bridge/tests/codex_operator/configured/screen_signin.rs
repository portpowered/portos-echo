//! T3: paired HTTP and app-server handoff through the prebuilt Linux bridge.
use super::*;
use reqwest::{Client, StatusCode, Url};
use tokio::net::{TcpListener, TcpStream};

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
#[path = "screen_signin/embedded.rs"]
mod embedded;
#[path = "screen_signin/operator.rs"]
mod operator;

const CODE: &str = "TEST-CODE";
const VERIFY: &str = "https://example.invalid/verify"; // lint-rules: allow-literal fake sign-in URI is displayed only
const EPOCH: &str = "1800000000";

struct Journey {
    fixture: Fixture,
    listener: TcpListener,
    process: Process,
    client: Client,
    screen: SocketAddr,
    trace: PathBuf,
}

impl Journey {
    async fn start(mode: &str, initially_linked: bool) -> Self {
        Self::configured(mode, initially_linked, None).await
    }

    async fn configured(mode: &str, initially_linked: bool, issuer: Option<&str>) -> Self {
        let fixture = Fixture::new(mode);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        if let Some(issuer) = issuer {
            super::restart_v2::configure(&fixture, port, issuer);
        } else {
            restart::binary_home(&fixture, port);
        }
        if mode == "chatgpt" {
            std::fs::write(fixture.home.join("mode"), "screen-account").unwrap();
            std::fs::write(fixture.home.join("screen-recovery"), "").unwrap();
            if initially_linked {
                std::fs::write(fixture.home.join("auth.json"), "synthetic account").unwrap();
            }
        } else {
            std::fs::write(fixture.directory.path().join("credential"), "synthetic-nominated-key").unwrap();
        }
        let loopback = issuer.unwrap_or("http://127.0.0.1:1");
        let process = Process::spawn(super::super::voice_entry::command(&fixture).args([
            "--live-loopback",
            loopback,
            "--model-loopback",
            loopback,
            "--sim-clock",
            "--sim-epoch",
            EPOCH,
        ]));
        let trace = fixture.directory.path().join("trace");
        let screen = screen_address(&trace, 0).await;
        let client = Client::builder()
            .no_proxy()
            .timeout(OBSERVATION_TIMEOUT)
            .build()
            .unwrap();
        Self {
            fixture,
            listener,
            process,
            client,
            screen,
            trace,
        }
    }

    async fn ready(&mut self) -> TcpStream {
        restart::binary_ready(&self.listener, &mut self.process).await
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

    async fn health(&self) -> Value {
        health_snapshot(&self.trace).await
    }

    fn methods(&self) -> Vec<String> {
        std::fs::read_to_string(self.fixture.home.join("methods"))
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn launches(&self) -> usize {
        std::fs::read_to_string(self.fixture.home.join("launches"))
            .unwrap()
            .lines()
            .count()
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
        assert_private(&[&logs, &stdout, &trace]);
        super::super::host::released(&self.fixture).await;
    }
}

async fn post_action(
    client: &Client,
    screen: SocketAddr,
    action: &Value,
    token: Option<&str>,
    origin: Option<&str>,
) -> StatusCode {
    let mut url = Url::parse("http://127.0.0.1/actions").unwrap();
    url.set_port(Some(screen.port())).unwrap();
    if let Some(token) = token {
        url.query_pairs_mut().append_pair("token", token);
    }
    let mut request = client.post(url).json(action);
    if let Some(origin) = origin {
        request = request.header("origin", origin);
    }
    request.send().await.unwrap().status()
}

async fn health_snapshot(path: &Path) -> Value {
    let rows = trace(path);
    let address = rows[0]["health_addr"]
        .as_str()
        .or_else(|| rows.iter().find(|row| row["event"] == "bridge.started")?["health_addr"].as_str())
        .unwrap();
    let response = crate::health(address, "GET", "/healthz").await;
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
}

fn assert_private(captures: &[&str]) {
    for capture in captures {
        for private in [
            CODE,
            VERIFY,
            operator::NEXT_CODE,
            operator::NEXT_VERIFY,
            "synthetic private error",
        ] {
            assert_eq!(capture.matches(private).count(), 0);
        }
    }
}

async fn state(events: &mut bridge_wire_screen::ScreenEvents, expected: &str) -> Value {
    loop {
        let frame = events.next(expected).await.unwrap().unwrap();
        if frame["state"]["state"] == expected {
            return frame["state"].clone();
        }
    }
}

fn relink_state(message: &str, muted: bool) -> Value {
    json!({"state":"open_ai_relink","message":message,"starting":false,"muted":muted})
}

/// Check the lifetime-scoped id, then normalize it to `attempt-N` for exact comparison.
fn attempt_id(state: &mut Value, number: u64) -> String {
    let id = state["attempt_id"].as_str().unwrap().to_owned();
    let token = id.strip_prefix(&format!("attempt-{number}-")).unwrap();
    assert_eq!(token.len(), 16);
    assert!(token.bytes().all(|byte| byte.is_ascii_hexdigit()));
    state["attempt_id"] = json!(format!("attempt-{number}"));
    id
}

async fn challenge(journey: &Journey, events: &mut bridge_wire_screen::ScreenEvents, muted: bool, number: u64) {
    let mut signin = state(events, "open_ai_signin").await;
    attempt_id(&mut signin, number);
    assert_eq!(
        signin,
        json!({"state":"open_ai_signin","attempt_id":format!("attempt-{number}"),"user_code":CODE,
            "verification_uri":VERIFY,"expires_at_unix":1_800_000_300_u64,"muted":muted})
    );
    let kind = std::fs::read_to_string(journey.fixture.home.join("login-type")).unwrap();
    assert_eq!(kind, "chatgptDeviceCode");
    assert_eq!(
        journey
            .methods()
            .iter()
            .filter(|method| *method == "account/login/start")
            .count(),
        1
    );
    assert_eq!(journey.health().await["relink_required"], true);
}

#[tokio::test]
#[ignore = "T3 uses a prebuilt Linux bridge, local Python, and paired IPv4 HTTP"]
async fn t3_bridge_screen_signin_success_without_account_keeps_health_latched() {
    let mut journey = Journey::start("chatgpt", false).await;
    let mut events = bridge_wire_screen::ScreenEvents::connect(journey.screen.port()).await;
    assert_eq!(
        state(&mut events, "open_ai_relink").await,
        relink_state("Relink to sign in to ChatGPT.", false)
    );
    journey.relink().await;
    challenge(&journey, &mut events, false, 1).await;
    journey
        .fixture
        .control()
        .await
        .write_all(b"success-no-account")
        .await
        .unwrap();
    let unlinked = relink_state("ChatGPT still needs sign-in. Relink to try again.", false);
    while state(&mut events, "open_ai_relink").await != unlinked {}
    assert_eq!(journey.health().await["relink_required"], true);
    assert_eq!(journey.launches(), 3);
    drop(events);
    journey.finish(1).await;
    let rows = trace(&journey.trace);
    assert_eq!(rows.iter().filter(|row| row["event"] == "bridge.ready").count(), 0);
    let receipt = rows.iter().find(|row| row["event"] == "auth.signin_completed").unwrap();
    assert_eq!(receipt["reason"], Value::Null);
}
