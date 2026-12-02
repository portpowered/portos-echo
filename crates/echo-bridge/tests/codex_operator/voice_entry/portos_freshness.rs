//! T3: prebuilt bridge, rotating Port OS loopback issuer and real state CLI.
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
        self.mock.state.lock().unwrap().endpoint.device_id = Some(device);
    }

    async fn upgrade(&self, generation: u64) -> WebSocketStream<tokio::net::TcpStream> {
        let (socket, _) = self.gateway.accept().await.unwrap();
        accept_hdr_async(socket, |request: &Request, response: Response| {
            let token = request.headers()["authorization"]
                .to_str()
                .unwrap()
                .strip_prefix("Bearer ")
                .unwrap();
            assert_eq!(token, format!("endpoint-access-{generation}"));
            assert!(self.mock.admits_gateway(token));
            Ok(response)
        })
        .await
        .unwrap()
    }
}

fn configure_portos(root: &Path, issuer: &Issuer) {
    let path = root.join("bridge.toml");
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
    fs::write(path, format!("{text}\nca_file='{}'\n[portos_endpoint]\nenabled=false\ndevice_name='{NAME}'\ngateway_url='{gateway}/devices/{{authLinkId}}'\n", root.join("portos.crt").display())).unwrap();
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

#[tokio::test]
#[ignore = "T3 requires prebuilt echo-bridge, Python and OpenSSL"]
async fn t3_portos_grant_freshness() {
    let (fixture, satellite) = installation().await;
    let root = fixture.directory.path();
    let issuer = Issuer::start(root).await;
    configure_portos(root, &issuer);
    let mut process = Process::spawn(&mut command(&fixture));
    let connected = await_ready(&satellite, &mut process).await;
    let path = root.join("trace");
    let client = reqwest::Client::new();
    let op = super::super::settings_link::operator_url(&path);
    super::super::settings_link::operate(&client, &op, "link", "linked").await;
    let initial = copied(root, 0);
    process.finish(0).await;
    drop(connected);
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
    let _connected = await_ready(&satellite, &mut process).await;
    let mut gateway = issuer.upgrade(3).await;
    copied(root, 2);
    gateway
        .send(Message::Close(Some(CloseFrame {
            code: CloseCode::from(4403),
            reason: "synthetic".into(),
        })))
        .await
        .unwrap();
    let _fresh = issuer.upgrade(4).await;
    let final_record = copied(root, 3);
    process.finish(0).await;
    assert_rotations(&issuer, &path);

    fs::write(root.join(COPY), initial).unwrap();
    fixture
        .invoke(
            &["state", "restore", "--config", "bridge.toml", "--last-good"],
            0,
            "portos_grant: skipped (older than live)\nrestored: config screen_pairing chatgpt_auth\n",
            "",
        )
        .await;
    assert!(
        fs::read(root.join(LIVE)).unwrap() == final_record,
        "offline restore changed the current grant"
    );
    writeln!(
        std::io::stdout().lock(),
        "three issuer rotations; generation 3 live equals last-good; portos_grant: skipped (older than live)"
    )
    .unwrap();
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
