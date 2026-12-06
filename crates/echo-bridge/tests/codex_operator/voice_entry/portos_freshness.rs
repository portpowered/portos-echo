//! T3: prebuilt bridge, rotating Port OS loopback issuer and real state CLI.
use super::super::settings_link::{operate, operator_url};
use super::{auth_mode_isolation::connect_satellite, *};
use echo_mcp_auth::{
    CredentialStore as _, EndpointRegistration, FileStore,
    mock::{AUTH_LINK, ECHO_ENDPOINT_ID, Mock, metadata},
};
use futures_util::SinkExt as _;
use std::fs;
use tokio_tungstenite::{
    WebSocketStream, accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{Callback, ErrorResponse, Request, Response},
        protocol::{CloseFrame, frame::coding::CloseCode},
    },
};

mod restart;

const NAME: &str = "Synthetic Echo";
const EPOCH: u64 = 1_800_000_000;
const LIVE: &str = "portos/grant.json";
const COPY: &str = "last-good/current/portos/grant.json";

struct Issuer {
    _tls: tokio::process::Child,
    mock: Mock,
    gateway: TcpListener,
}

impl Issuer {
    async fn start(root: &Path) -> Self {
        generate_certificate(root).await;
        let mut tls = Command::new("python3")
            .args(["-c", include_str!("portos_tls.py")])
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let port = BufReader::new(tls.stdout.take().unwrap())
            .lines()
            .next_line()
            .await
            .unwrap()
            .unwrap()
            .parse()
            .unwrap();
        let (mock, backend) = Mock::behind_tls(port, EPOCH).await.unwrap();
        let gateway = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let setup = format!("{backend} {}\n", gateway.local_addr().unwrap().port());
        tls.stdin.take().unwrap().write_all(setup.as_bytes()).await.unwrap();
        mock.enable_endpoint_audience().unwrap();
        {
            let mut state = mock.state.lock().unwrap();
            let mut metadata = metadata(&mock.base);
            metadata["registration_endpoint"] = json!(format!("{}/synthetic-registration", mock.base));
            state.metadata = Some(metadata);
            state.fault = Some((
                "/synthetic-registration".into(),
                201,
                json!({"client_id": "synthetic-dcr"}),
            ));
        }
        Self {
            _tls: tls,
            mock,
            gateway,
        }
    }

    fn spawn(&self, fixture: &EmbeddedVoice) -> Process {
        self.mock.state.lock().unwrap().elapsed = Some(0);
        Process::spawn(
            fixture
                .command()
                .args(["--sim-clock", "--sim-epoch", &EPOCH.to_string()]),
        )
    }

    async fn advance(&self, process: &mut Process, milliseconds: u64, elapsed: u64) {
        self.mock.state.lock().unwrap().elapsed = Some(elapsed);
        let command = json!({"action":"advance_clock","milliseconds":milliseconds});
        let receipt = process.command(&command.to_string()).await;
        assert_eq!(
            serde_json::from_str::<Value>(&receipt).unwrap(),
            json!({"event":"bridge.clock_advanced","milliseconds":milliseconds})
        );
    }

    /// Start from a previously claimed endpoint, so the observed rotations are
    /// the two installation refreshes and the gateway's fresh-token retry. The
    /// route record names the Port OS Device plugin, as the bridge's own
    /// pairing leaves it; without one the bridge would migrate an echo-show
    /// pairing.
    async fn claim(&self, root: &Path) {
        let registration = EndpointRegistration::open(&root.join("portos")).unwrap();
        let live = echo_mcp_auth::GrantRecord::read(&fs::read(root.join(LIVE)).unwrap()).unwrap();
        let exchange = registration
            .exchange(NAME, &live.pairing.unwrap())
            .await
            .unwrap()
            .unwrap();
        registration
            .complete_exchange(exchange, AUTH_LINK.into())
            .await
            .unwrap();
        let device = registration.device_id().await;
        registration
            .remember_endpoint(AUTH_LINK, ECHO_ENDPOINT_ID.into())
            .await
            .unwrap();
        let record = json!({"pluginId":echo_contracts::endpoint::ECHO_PLUGIN_ID}).to_string();
        let route = FileStore::open(&root.join("portos/portos-endpoint")).unwrap();
        route.save("route.json", record.as_bytes()).unwrap();
        self.mock.already_claimed(device).unwrap();
    }

    async fn upgrade(&self, generation: u64, trace_path: &Path) -> WebSocketStream<tokio::net::TcpStream> {
        let accepted = tokio::time::timeout(Duration::from_secs(8), self.gateway.accept()).await;
        assert!(
            accepted.is_ok(),
            "gateway upgrade timed out: {:?}",
            endpoint_observations(trace_path)
        );
        let (socket, _) = accepted.unwrap().unwrap();
        accept_hdr_async(socket, Upgrade(&self.mock, generation)).await.unwrap()
    }
}

struct Upgrade<'a>(&'a Mock, u64);

impl Callback for Upgrade<'_> {
    fn on_request(self, request: &Request, response: Response) -> Result<Response, ErrorResponse> {
        let token = request.headers()["authorization"]
            .to_str()
            .unwrap()
            .strip_prefix("Bearer ")
            .unwrap();
        assert!(
            token == format!("endpoint-access-{}", self.1),
            "wrong gateway audience or generation"
        );
        assert!(self.0.state.lock().unwrap().admits_gateway(token));
        Ok(response)
    }
}

async fn generate_certificate(root: &Path) {
    let certificate = Command::new("openssl")
        .current_dir(root)
        .args([
            "req",
            "-x509",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:P-256",
            "-nodes",
            "-days",
            "1",
            "-subj",
            "/CN=synthetic",
            "-addext",
            "subjectAltName=IP:127.0.0.1",
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-addext",
            "extendedKeyUsage=serverAuth",
            "-out",
            "portos.crt",
            "-keyout",
            "portos.pem",
        ])
        .output()
        .await
        .unwrap();
    assert!(certificate.status.success());
}

async fn installation() -> EmbeddedVoice {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    let path = fixture.root().join("bridge.toml");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(
        path,
        text.replace("session_max_seconds = 600", "session_max_seconds = 60"),
    )
    .unwrap();
    fixture
}

fn configure_portos(root: &Path, issuer: &Issuer) {
    let path = root.join("bridge.toml");
    let home = root.join("agent-home");
    fs::create_dir(&home).unwrap();
    fs::write(home.join("settings.toml"), "").unwrap();
    let gateway = issuer.mock.base.replacen("https://", "wss://", 1);
    let text = fs::read_to_string(&path).unwrap().replace(
        "[mcp]\nserver = []\n",
        &format!(
            "[mcp]\nstate_dir='{}'\nscopes=['endpoint:read']\noperator_listen='127.0.0.1:0'\n\
         [[mcp.server]]\nname='portos'\nurl='{}/mcp'\nauth='portos_device_code'\n",
            root.join("portos").display(),
            issuer.mock.base
        ),
    );
    fs::write(&path, format!("{text}\nca_file='{}'\n[portos_endpoint]\nenabled=false\ndevice_name='{NAME}'\ngateway_url='{gateway}/devices/{{authLinkId}}'\n[clock]\nservers=[]\n[home]\ndir='{}'\n", root.join("portos.crt").display(), home.display())).unwrap();
    echo_config::BridgeConfig::load(path).unwrap();
}

fn endpoint_observations(trace_path: &Path) -> Vec<(String, Value)> {
    fs::read_to_string(trace_path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|row| {
            let event = row["event"].as_str()?;
            event
                .starts_with("endpoint.")
                .then(|| (event.to_owned(), row["reason"].clone()))
        })
        .collect()
}

fn copied(root: &Path, generation: u64) -> Vec<u8> {
    let live = fs::read(root.join(LIVE)).unwrap();
    assert!(
        live == fs::read(root.join(COPY)).unwrap(),
        "grant copy differs at generation {generation}"
    );
    let public = echo_mcp_auth::GrantRecord::read(&live).unwrap();
    assert!(public.linked);
    assert_eq!(public.generation, Some(generation));
    live
}

async fn ready(listener: &TcpListener, process: &mut Process) -> tokio::net::TcpStream {
    let connected = tokio::select! {
        connected = tokio::time::timeout(Duration::from_secs(8), connect_satellite(listener)) =>
            connected.map_err(|_| "bridge did not complete its satellite probe".to_owned()),
        status = process.child.wait() => Err(format!("bridge exited {status:?} before the satellite probe: {}", process.stderr().await)),
    }.unwrap();
    assert_eq!(process.line().await, r#"{"event":"bridge.ready"}"#);
    connected
}

async fn linked(fixture: &EmbeddedVoice, issuer: &Issuer) -> (Process, tokio::net::TcpStream) {
    let root = fixture.root();
    configure_portos(root, issuer);
    let mut process = issuer.spawn(fixture);
    let connected = ready(&fixture.satellite, &mut process).await;
    assert_pair(issuer, &mut process, &root.join("trace"), json!({"outcome":"linked"})).await;
    (process, connected)
}

async fn assert_pair(issuer: &Issuer, process: &mut Process, path: &Path, outcome: Value) {
    let mut response = reqwest::Client::new()
        .post(operator_url(path))
        .bearer_auth("synthetic-screen-pair")
        .header(reqwest::header::ACCEPT, "text/event-stream")
        .json(&json!({"operation":"link"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let challenge = operator_event(&mut response).await;
    assert_eq!(challenge["state"]["state"], "link_code", "{challenge}");
    issuer.advance(process, 5000, 5).await;
    assert_eq!(operator_event(&mut response).await, outcome);
}

async fn operator_event(response: &mut reqwest::Response) -> Value {
    let mut event = Vec::new();
    while !event.ends_with(b"\n\n") {
        let chunk = tokio::time::timeout(Duration::from_secs(8), response.chunk())
            .await
            .unwrap();
        event.extend(chunk.unwrap().unwrap());
    }
    serde_json::from_slice(event.strip_prefix(b"data: ").unwrap()).unwrap()
}

#[tokio::test]
#[ignore = "T3 requires prebuilt embedded echo-bridge, Python and OpenSSL"]
async fn t3_portos_grant_freshness() {
    let fixture = installation().await;
    let root = fixture.root();
    let issuer = Issuer::start(root).await;
    let (mut process, connected) = linked(&fixture, &issuer).await;
    let path = root.join("trace");
    let initial = copied(root, 0);
    process.finish(0).await;
    drop(connected);
    let installation = fs::read(root.join("codex-home/installation_id")).unwrap();
    fixture
        .invoke(
            &[
                "state",
                "snapshot",
                "--config",
                "bridge.toml",
                "--tag",
                "before-rotation",
            ],
            0,
            "snapshot before-rotation: config,screen_pairing,portos_grant,chatgpt_auth,codex_installation,settings\n",
            "",
        )
        .await;
    issuer.claim(root).await;
    let config = root.join("bridge.toml");
    fs::write(
        &config,
        fs::read_to_string(&config)
            .unwrap()
            .replace("enabled=false", "enabled=true"),
    )
    .unwrap();
    fs::remove_file(&path).unwrap();
    let final_record = rotate_gateway(&fixture, &issuer, &path).await;
    fs::write(root.join(COPY), initial).unwrap();
    assert_stale_restore(&fixture, &final_record).await;
    assert_eq!(fs::read(root.join("codex-home/installation_id")).unwrap(), installation);
    writeln!(
        std::io::stdout().lock(),
        "three issuer rotations; generation 3 live equals last-good; portos_grant: skipped (older than live)"
    )
    .unwrap();
}

async fn rotate_gateway(fixture: &EmbeddedVoice, issuer: &Issuer, trace: &Path) -> Vec<u8> {
    let root = fixture.root();
    let mut process = issuer.spawn(fixture);
    let _connected = ready(&fixture.satellite, &mut process).await;
    // The endpoint may have started waiting before the startup grant was admitted.
    issuer.advance(&mut process, 500, 0).await;
    let mut gateway = issuer.upgrade(3, trace).await;
    copied(root, 2);
    gateway
        .send(Message::Close(Some(CloseFrame {
            code: CloseCode::from(4403),
            reason: "synthetic".into(),
        })))
        .await
        .unwrap();
    bridge_wire_auth_failure::wait_event(trace, "endpoint.gateway_closed", &mut process).await;
    // Cover the one-second retry and its maximum 250 ms jitter.
    issuer.advance(&mut process, 1251, 1).await;
    let _fresh = issuer.upgrade(4, trace).await;
    let final_record = copied(root, 3);
    process.finish(0).await;
    assert_rotations(issuer, trace);
    final_record
}

async fn assert_stale_restore(fixture: &EmbeddedVoice, final_record: &[u8]) {
    let root = fixture.root();
    for selector in [&["--last-good"][..], &["--tag", "before-rotation"][..]] {
        let mut args = vec!["state", "restore", "--config", "bridge.toml"];
        args.extend_from_slice(selector);
        fixture
            .invoke(
                &args,
                0,
                concat!(
                    "portos_grant: skipped (older than live)\n",
                    "restored: config screen_pairing chatgpt_auth codex_installation settings\n"
                ),
                "",
            )
            .await;
        assert!(
            fs::read(root.join(LIVE)).unwrap().as_slice() == final_record,
            "offline restore changed the current grant"
        );
    }
}

#[tokio::test]
#[ignore = "T3 requires prebuilt embedded echo-bridge, Python and OpenSSL"]
async fn t3_portos_grant_freshness_backup_failure_leaves_live_usable() {
    let fixture = installation().await;
    let root = fixture.root();
    let issuer = Issuer::start(root).await;
    let (mut process, connected) = linked(&fixture, &issuer).await;
    let old = copied(root, 0);
    let file = root
        .join(COPY)
        .with_file_name(format!(".grant.json.tmp-{}", process.child.id().unwrap()));
    fs::write(file, b"injected collision").unwrap();
    let path = root.join("trace");
    let client = reqwest::Client::new();
    operate(&client, &operator_url(&path), "refresh", "refreshed").await;
    let live = fs::read(root.join(LIVE)).unwrap();
    assert_eq!(echo_mcp_auth::GrantRecord::read(&live).unwrap().generation, Some(1));
    assert!(fs::read(root.join(COPY)).unwrap() == old, "old backup was replaced");
    assert_live_token_usable(root, &issuer.mock.base, &live).await;
    process.finish(0).await;
    drop(connected);
    assert_eq!(
        trace(&path)
            .iter()
            .filter(|row| row["event"] == "state.save_failed"
                && row["trigger"] == "portos_rotation"
                && row["reason"] == "io")
            .count(),
        1
    );

    fs::remove_file(root.join(LIVE)).unwrap();
    fs::remove_file(&path).unwrap();
    let mut process = issuer.spawn(&fixture);
    let _connected = ready(&fixture.satellite, &mut process).await;
    process.finish(0).await;
    assert!(!root.join(LIVE).exists());
    assert_eq!(
        trace(&path)
            .iter()
            .filter(|row| row["event"] == "state.restored" && row["item"] == "portos_grant")
            .count(),
        0
    );
    let requests = &issuer.mock.state.lock().unwrap().requests;
    assert_eq!(
        requests
            .iter()
            .filter(|request| request
                .form
                .get("grant_type")
                .is_some_and(|kind| kind == "refresh_token"))
            .count(),
        1
    );
}

async fn assert_live_token_usable(root: &Path, base: &str, live: &[u8]) {
    let grant: Value = serde_json::from_slice(live).unwrap();
    let cert = reqwest::Certificate::from_pem(&fs::read(root.join("portos.crt")).unwrap()).unwrap();
    let mcp = reqwest::Client::builder()
        .no_proxy()
        .add_root_certificate(cert)
        .build()
        .unwrap();
    let response = mcp
        .post(format!("{base}/mcp"))
        .bearer_auth(grant["grant"]["access_token"].as_str().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
}

fn assert_rotations(issuer: &Issuer, path: &Path) {
    let rows = trace(path);
    let saves: Vec<_> = rows
        .iter()
        .filter(|row| row["event"] == "state.saved" && row["trigger"] == "portos_rotation")
        .collect();
    assert_eq!(saves.len(), 3);
    assert!(saves.iter().all(|row| row["items"] == json!(["portos_grant"])));
    assert_eq!(
        rows.iter()
            .filter(|row| row["event"] == "endpoint.gateway_connecting" && row["fresh_token"] == true)
            .count(),
        1
    );
    let state = issuer.mock.state.lock().unwrap();
    let rotations: Vec<_> = state
        .requests
        .iter()
        .filter(|request| {
            request
                .form
                .get("grant_type")
                .is_some_and(|kind| kind == "refresh_token")
        })
        .collect();
    for ((request, audience), token) in rotations
        .iter()
        .zip([
            format!("{}/mcp", issuer.mock.base),
            issuer.mock.base.clone(),
            issuer.mock.base.clone(),
        ])
        .zip(["refresh-1", "refresh-2", "refresh-3"])
    {
        assert_eq!(request.form["resource"], audience);
        assert_eq!(request.form["refresh_token"], token);
        assert_eq!(request.status, Some(200));
    }
    assert_eq!(rotations.len(), 3);
}
