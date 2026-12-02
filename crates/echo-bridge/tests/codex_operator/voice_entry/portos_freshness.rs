//! T3: prebuilt bridge, rotating Port OS loopback issuer and real state CLI.
use super::super::settings_link::{operate, operator_url};
use super::{
    auth_mode_isolation::{await_ready, installation},
    *,
};
use echo_mcp_auth::{
    EndpointRegistration,
    mock::{AUTH_LINK, ECHO_ENDPOINT_ID, Mock, metadata},
};
use futures_util::SinkExt as _;
use std::fs;
use tokio_tungstenite::{
    WebSocketStream, accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{Request, Response},
        protocol::{CloseFrame, frame::coding::CloseCode},
    },
};

mod restart;

const NAME: &str = "Synthetic Echo";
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
        let (mock, backend) = Mock::behind_tls(port).await.unwrap();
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

    /// Start from a previously claimed endpoint, so the observed rotations are
    /// the two installation refreshes and the gateway's fresh-token retry.
    async fn claim(&self, root: &Path) {
        let registration = EndpointRegistration::open(&root.join("portos")).unwrap();
        let exchange = registration.exchange(NAME).await.unwrap().unwrap();
        registration
            .complete_exchange(exchange, AUTH_LINK.into())
            .await
            .unwrap();
        let device = registration.device_id().await;
        registration
            .remember_endpoint(AUTH_LINK, ECHO_ENDPOINT_ID.into())
            .await
            .unwrap();
        self.mock.already_claimed(device).unwrap();
    }

    async fn upgrade(&self, generation: u64, trace_path: &Path) -> WebSocketStream<tokio::net::TcpStream> {
        let (socket, _) = tokio::time::timeout(Duration::from_secs(8), self.gateway.accept())
            .await
            .unwrap_or_else(|_| panic!("gateway upgrade timed out: {:?}", endpoint_observations(trace_path)))
            .unwrap();
        accept_hdr_async(socket, |request: &Request, response: Response| {
            let token = request.headers()["authorization"]
                .to_str()
                .unwrap()
                .strip_prefix("Bearer ")
                .unwrap();
            assert!(
                token == format!("endpoint-access-{generation}"),
                "wrong gateway audience or generation"
            );
            assert!(self.mock.state.lock().unwrap().admits_gateway(token));
            Ok(response)
        })
        .await
        .unwrap()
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

async fn ready(satellite: &TcpListener, process: &mut Process) -> tokio::net::TcpStream {
    if let Ok(stream) = tokio::time::timeout(Duration::from_secs(8), await_ready(satellite, process)).await {
        return stream;
    }
    if process.child.try_wait().unwrap().is_some() {
        panic!("bridge exited before ready: {}", process.stderr().await);
    }
    panic!("bridge did not reach ready");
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

async fn linked(fixture: &Fixture, satellite: &TcpListener, issuer: &Issuer) -> (Process, tokio::net::TcpStream) {
    let root = fixture.directory.path();
    configure_portos(root, issuer);
    let mut process = Process::spawn(&mut command(fixture));
    let connected = ready(satellite, &mut process).await;
    let op = operator_url(&root.join("trace"));
    tokio::time::timeout(
        Duration::from_secs(8),
        operate(&reqwest::Client::new(), &op, "link", "linked"),
    )
    .await
    .expect("Port OS pairing did not complete");
    (process, connected)
}

#[tokio::test]
#[ignore = "T3 requires prebuilt echo-bridge, Python and OpenSSL"]
async fn t3_portos_grant_freshness() {
    let (fixture, satellite) = installation().await;
    let root = fixture.directory.path();
    let issuer = Issuer::start(root).await;
    let (mut process, connected) = linked(&fixture, &satellite, &issuer).await;
    let path = root.join("trace");
    let initial = copied(root, 0);
    process.finish(0).await;
    drop(connected);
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
            "snapshot before-rotation: config,screen_pairing,portos_grant,chatgpt_auth,settings\n",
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

    let mut process = Process::spawn(&mut command(&fixture));
    let (_connected, mut gateway) = tokio::join!(ready(&satellite, &mut process), issuer.upgrade(3, &path));
    copied(root, 2);
    gateway
        .send(Message::Close(Some(CloseFrame {
            code: CloseCode::from(4403),
            reason: "synthetic".into(),
        })))
        .await
        .unwrap();
    let _fresh = issuer.upgrade(4, &path).await;
    let final_record = copied(root, 3);
    process.finish(0).await;
    assert_rotations(&issuer, &path);

    fs::write(root.join(COPY), initial).unwrap();
    assert_stale_restore(&fixture, &final_record).await;
    writeln!(
        std::io::stdout().lock(),
        "three issuer rotations; generation 3 live equals last-good; portos_grant: skipped (older than live)"
    )
    .unwrap();
}

async fn assert_stale_restore(fixture: &Fixture, final_record: &[u8]) {
    let root = fixture.directory.path();
    for selector in [&["--last-good"][..], &["--tag", "before-rotation"][..]] {
        let mut args = vec!["state", "restore", "--config", "bridge.toml"];
        args.extend_from_slice(selector);
        fixture
            .invoke(
                &args,
                0,
                "portos_grant: skipped (older than live)\nrestored: config screen_pairing chatgpt_auth settings\n",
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
#[ignore = "T3 requires prebuilt echo-bridge, Python and OpenSSL"]
async fn t3_portos_grant_freshness_backup_failure_leaves_live_usable() {
    let (fixture, satellite) = installation().await;
    let root = fixture.directory.path();
    let issuer = Issuer::start(root).await;
    let (mut process, connected) = linked(&fixture, &satellite, &issuer).await;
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
    let mut process = Process::spawn(&mut command(&fixture));
    let _connected = ready(&satellite, &mut process).await;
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
        .post(format!("{}/mcp", base))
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
