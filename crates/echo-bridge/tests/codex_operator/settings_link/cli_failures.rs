//! T3: the Port OS `link` and `--refresh-now` CLI print fixed failure texts against the configured Codex owner.
use super::*;

const EPOCH: u64 = 1_800_000_000;

/// A running configured owner whose nominated config names its operator listener.
struct Session {
    fixture: EmbeddedVoice,
    mock: Mock,
    process: Process,
    screen: Lines<BufReader<tokio::net::TcpStream>>,
    _satellite: tokio::net::TcpStream,
}

impl Session {
    async fn start() -> Self {
        let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
        let mock = Mock::bind_at_epoch(EPOCH).await.unwrap();
        mock.state.lock().unwrap().elapsed = Some(0);
        configure(&fixture, &mock.base);
        let mut process = spawn(&fixture, EPOCH);
        let satellite = configured::embedded_ready(&fixture, &mut process).await;
        let path = fixture.root().join("trace");
        let operator = operator_url(&path);
        let config = fixture.root().join("bridge.toml");
        let text = std::fs::read_to_string(&config).unwrap().replace(
            r#"operator_listen = "127.0.0.1:0""#,
            &format!(r#"operator_listen = "127.0.0.1:{}""#, operator.port().unwrap()),
        );
        std::fs::write(config, text).unwrap();
        let address = screen_address(&path, 0).await;
        let screen = bridge_wire_screen::stream(&address.to_string()).await;
        Self {
            fixture,
            mock,
            process,
            screen,
            _satellite: satellite,
        }
    }

    fn operator(&self, verb: &str) -> tokio::task::JoinHandle<std::process::Output> {
        let mut command = self.fixture.operator_command(&[verb, "--config", "bridge.toml"]);
        tokio::spawn(async move { command.output().await.unwrap() })
    }

    /// Start a CLI link, let the owner show the code, then let one poll answer.
    async fn link(&mut self) -> std::process::Output {
        let link = self.operator("link");
        while bridge_wire_screen::state(&mut self.screen).await["state"] != "link_code" {}
        self.mock.state.lock().unwrap().elapsed = Some(5);
        idle_probe::advance(&mut self.process, 5000).await;
        tokio::time::timeout(OBSERVATION_TIMEOUT, link).await.unwrap().unwrap()
    }

    async fn finish(self) {
        let Self {
            fixture,
            mock,
            mut process,
            screen,
            _satellite,
        } = self;
        // A connected stream at shutdown would count as a dropped screen client.
        drop(screen);
        finish(&fixture, &mut process).await;
        drop(mock);
    }
}

#[track_caller]
fn assert_output(output: &std::process::Output, code: i32, stdout: &str, stderr: &str) {
    assert_eq!(
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
        (Some(code), stdout.into(), stderr.into()),
        "operator result (exit code, stdout, stderr)"
    );
}

fn guidance(issuer: &str) -> String {
    format!("Verification URL: {issuer}/approve\nUser code: TEST-CODE\n")
}

async fn refused_link(category: &str, message: &str) {
    let mut session = Session::start().await;
    session.mock.state.lock().unwrap().polling.push_back(category.into());
    let output = session.link().await;
    assert_output(
        &output,
        1,
        &guidance(&session.mock.base),
        &format!("echo-bridge: {message}\n"),
    );
    session.finish().await;
}

/// Link, then make the next refresh fail by its storage or its OAuth transport.
async fn failed_refresh(storage: bool, message: &str) {
    let mut session = Session::start().await;
    let output = session.link().await;
    let linked = format!("{}MCP linked\n", guidance(&session.mock.base));
    assert_output(&output, 0, &linked, "");
    if storage {
        let grant = session.fixture.root().join("grant/grant.json");
        std::fs::rename(&grant, session.fixture.root().join("retained.private.json")).unwrap();
        std::fs::create_dir(&grant).unwrap();
    } else {
        let fault = ("/custom/token".into(), 503, json!({"private":"do not print"}));
        session.mock.state.lock().unwrap().fault = Some(fault);
    }
    let refresh = session.operator("--refresh-now");
    let output = tokio::time::timeout(OBSERVATION_TIMEOUT, refresh)
        .await
        .unwrap()
        .unwrap();
    assert_output(&output, 1, "", &format!("echo-bridge: {message}\n"));
    session.finish().await;
}

#[tokio::test]
#[ignore = "T3 uses the prebuilt embedded bridge and loopback OAuth/operator HTTP"]
async fn t3_mcp_link_cli_denial_prints_fixed_text() {
    refused_link("access_denied", "Link approval denied").await;
}

#[tokio::test]
#[ignore = "T3 uses the prebuilt embedded bridge and loopback OAuth/operator HTTP"]
async fn t3_mcp_link_cli_expiry_prints_fixed_text() {
    refused_link("expired_token", "Link code expired").await;
}

#[tokio::test]
#[ignore = "T3 uses the prebuilt embedded bridge and loopback OAuth/operator HTTP"]
async fn t3_mcp_refresh_cli_storage_failure_prints_fixed_text() {
    failed_refresh(true, "Grant storage failed; rotation may require recovery").await;
}

#[tokio::test]
#[ignore = "T3 uses the prebuilt embedded bridge and loopback OAuth/operator HTTP"]
async fn t3_mcp_refresh_cli_transport_failure_prints_fixed_text() {
    failed_refresh(false, "OAuth transport failed; operation may be incomplete").await;
}
