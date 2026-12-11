//! T3: prebuilt bridge, real embedded account generation and a loopback issuer.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use echo_codex::codex_supervisor::{HomeMode, LocalHome, SupervisorConfig};
use tokio::net::{TcpListener, TcpStream};

#[path = "embedded_signin_tls.rs"]
mod tls;

pub(super) const CODE: &str = "TEST-CODE";
const DEVICE: &str = "synthetic-device";
const AUTHORIZATION: &str = "synthetic-authorization";
const VERIFIER: &str = "synthetic-verifier";
pub(super) const ACCOUNT: &str = "00000000-0000-4000-8000-000000000001";
const ISSUER_TIMEOUT: Duration = Duration::from_secs(8);

pub(super) struct Issuer {
    listener: TcpListener,
    origin: String,
    proxy_origin: String,
    deny_proxy: tokio::task::JoinHandle<()>,
}

impl Issuer {
    pub(super) async fn bind() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = "http://127.0.0.1";
        let origin = format!("{base}:{}", listener.local_addr().unwrap().port());
        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_origin = format!("{base}:{}", proxy.local_addr().unwrap().port());
        let deny_proxy = tokio::spawn(refuse_proxy(proxy));
        Self {
            listener,
            origin,
            proxy_origin,
            deny_proxy,
        }
    }

    async fn bind_tls(root: &Path) -> (Self, tls::Peer) {
        let mut issuer = Self::bind().await;
        let peer = tls::Peer::start(root, issuer.listener.local_addr().unwrap().port()).await;
        issuer.origin = peer.origin.clone();
        (issuer, peer)
    }

    fn bridge(&self, root: &Path, verb: &str) -> Command {
        let mut command = bridge_wire_auth::command(root, &[verb, "--config", "bridge.toml"]);
        command
            .env_clear()
            .env("HOME", root)
            .env("CODEX_APP_SERVER_LOGIN_ISSUER", &self.origin)
            .env(
                "CODEX_REFRESH_TOKEN_URL_OVERRIDE",
                format!("{}/unexpected-refresh", self.origin),
            );
        // Optional upstream traffic is refused by a dedicated loopback proxy.
        // Issuer requests stay on the independently observed authorization listener.
        for key in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            command.env(key, &self.proxy_origin);
        }
        command.env("NO_PROXY", "127.0.0.1").env("no_proxy", "127.0.0.1");
        command
    }

    pub(super) fn configure_login(&self, command: &mut Command) {
        command.env("CODEX_APP_SERVER_LOGIN_ISSUER", &self.origin);
    }

    pub(super) fn verification_uri(&self) -> String {
        format!("{}/codex/device", self.origin)
    }

    async fn request(&self, path: &str, process: &mut Process) -> (TcpStream, String) {
        let receive = tokio::time::timeout(ISSUER_TIMEOUT, async {
            let mut stream = self.listener.accept().await.unwrap().0;
            let (headers, body) = bridge_wire_auth::request_body(&mut stream, "issuer").await;
            assert_eq!(headers.lines().next().unwrap(), format!("POST {path} HTTP/1.1"));
            (stream, body)
        });
        let request = tokio::select! {
            received = receive => received.map_err(|_| format!("missing issuer request {path}")),
            status = process.child.wait() => Err(format!("bridge exited before {path}: {status:?}; {}", process.stderr().await)),
        };
        request.unwrap()
    }

    pub(super) async fn issue_code(&self, process: &mut Process) {
        self.issue_named_code(process, CODE).await;
    }

    pub(super) async fn issue_named_code(&self, process: &mut Process, code: &str) {
        let (stream, request) = self.request("/api/accounts/deviceauth/usercode", process).await;
        let request: Value = serde_json::from_str(&request).unwrap();
        assert!(request["client_id"].as_str().is_some_and(|id| !id.is_empty()));
        respond(
            stream,
            200,
            json!({"device_auth_id":DEVICE,"user_code":code,"interval":"1"}),
        )
        .await;
    }

    async fn prompt(&self, process: &mut Process) -> String {
        self.issue_code(process).await;
        let url = format!("url: {}", self.verification_uri());
        assert_eq!(process.line().await, format!("code: {CODE}"));
        assert_eq!(process.line().await, url);
        format!("code: {CODE}\n{url}\n")
    }

    pub(super) async fn poll_login(&self, process: &mut Process) -> TcpStream {
        self.poll_named_login(process, CODE).await
    }

    pub(super) async fn poll_named_login(&self, process: &mut Process, code: &str) -> TcpStream {
        let (stream, body) = self.request("/api/accounts/deviceauth/token", process).await;
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap(),
            json!({"device_auth_id":DEVICE,"user_code":code})
        );
        stream
    }

    pub(super) async fn refuse(&self, poll: TcpStream) {
        respond(poll, 400, json!({"error":"synthetic-private-provider-error"})).await;
    }

    pub(super) async fn exchange(&self, poll: TcpStream, process: &mut Process) -> Value {
        respond(
            poll,
            200,
            json!({
                "authorization_code":AUTHORIZATION,"code_challenge":"synthetic-challenge","code_verifier":VERIFIER
            }),
        )
        .await;
        let (stream, body) = self.request("/oauth/token", process).await;
        let fields = bridge_wire_auth::fields(&body);
        assert_eq!(fields["grant_type"], "authorization_code");
        assert_eq!(fields["code"], AUTHORIZATION);
        assert_eq!(fields["code_verifier"], VERIFIER);
        assert_eq!(fields["redirect_uri"], format!("{}/deviceauth/callback", self.origin));
        let claims = json!({"exp": 4_000_000_000_u64, "email": "local@example.invalid",
            "https://api.openai.com/auth":{"chatgpt_account_id":ACCOUNT,"chatgpt_plan_type":"plus"}}); // lint-rules: allow-literal inert synthetic JWT claim key
        let token = format!(
            "{}.{}.{}",
            URL_SAFE_NO_PAD.encode(br#"{"alg":"none","typ":"JWT"}"#),
            URL_SAFE_NO_PAD.encode(claims.to_string()),
            URL_SAFE_NO_PAD.encode(b"synthetic-signature")
        );
        let issued = json!({"id_token":token,"access_token":token,"refresh_token":"synthetic-refresh"});
        respond(stream, 200, issued.clone()).await;
        issued
    }

    pub(super) async fn assert_no_extra_requests(&self) {
        assert!(!self.deny_proxy.is_finished());
        // The bridge has exited. A queued connection can have been closed
        // before its HTTP request was sent, so inspect its request line.
        while let Some(connection) = std::future::poll_fn(|cx| {
            std::task::Poll::Ready(match self.listener.poll_accept(cx) {
                std::task::Poll::Ready(connection) => Some(connection),
                std::task::Poll::Pending => None,
            })
        })
        .await
        {
            let (socket, _) = connection.unwrap();
            let mut request = BufReader::new(socket).lines();
            assert_eq!(
                tokio::time::timeout(ISSUER_TIMEOUT, request.next_line())
                    .await
                    .unwrap()
                    .unwrap(),
                None,
                "unexpected request reached the issuer"
            );
        }
    }
}

impl Drop for Issuer {
    fn drop(&mut self) {
        self.deny_proxy.abort();
    }
}

async fn refuse_proxy(listener: TcpListener) {
    loop {
        let (socket, _) = listener.accept().await.unwrap();
        let mut incoming = BufReader::new(socket);
        let mut line = String::new();
        if incoming.read_line(&mut line).await.is_ok_and(|length| length > 0) {
            let mut socket = incoming.into_inner();
            let _ = socket
                .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
        }
    }
}

pub(super) async fn managed_backend(home: &Path) -> tokio::task::JoinHandle<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let base = "http://127.0.0.1";
    let workspace = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let https = "https://127.0.0.1";
    let workspace_origin = format!("{https}:{}", workspace.local_addr().unwrap().port());
    std::fs::write(
        home.join("config.toml"),
        format!("chatgpt_base_url = \"{base}:{port}/backend-api\"\n"),
    )
    .unwrap();
    tokio::spawn(async move {
        // A successful login refreshes managed configuration before publishing
        // completion. These routes keep that reload on the same test boundary.
        loop {
            let mut stream = tokio::select! {
                // Codex requires a syntactically valid HTTPS workspace origin.
                // This fixture refuses optional workspace traffic on loopback.
                accepted = workspace.accept() => {
                    drop(accepted.unwrap());
                    continue;
                }
                accepted = listener.accept() => accepted.unwrap().0,
            };
            let Some((request, _)) = bridge_wire_auth::next_request(&mut stream, "managed backend").await else {
                continue;
            };
            let route = request.lines().next().unwrap();
            let reply = match route {
                "GET /backend-api/wham/config/bundle HTTP/1.1" => Ok(json!({})),
                "GET /backend-api/wham/settings/user HTTP/1.1" => Ok(json!({"commit_attribution_enabled":false})),
                "GET /backend-api/wham/accounts/check HTTP/1.1" | "GET /api/codex/accounts/check HTTP/1.1" => Ok(
                    json!({"accounts":[{"id":ACCOUNT,"workspace_backend_origin":workspace_origin,
                        "account_routing_override":"NO_CONSTRAINT"}]}),
                ),
                // Settings reads the synthetic account's voices (owner, 2026-12-04).
                "GET /backend-api/settings/voices?voice_mode=wingman HTTP/1.1" => {
                    Ok(json!({"selected":"cove","voices":[{"voice":"cove","name":"Cove"},{"voice":"maple"}]}))
                }
                _ => Err(format!("unexpected managed account route: {route}")),
            };
            // The same account change can drop a read after it is sent; its reply then has no reader.
            let _ = reply_with(stream, 200, reply.unwrap()).await;
        }
    })
}

async fn respond(stream: TcpStream, status: u16, reply: Value) {
    reply_with(stream, status, reply)
        .await
        .map_err(|error| format!("issuer: the bridge closed the connection before the {status} reply ({error})"))
        .unwrap();
}

async fn reply_with(mut stream: TcpStream, status: u16, reply: Value) -> std::io::Result<()> {
    let body = reply.to_string();
    stream.write_all(format!(
        "HTTP/1.1 {status} Result\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    ).as_bytes()).await
}

fn operator_config(root: &Path) -> PathBuf {
    let config = bridge_wire_auth::config(root, "chatgpt", "");
    std::fs::create_dir(root.join("credentials")).unwrap();
    std::fs::write(root.join("credentials/screen-pairing.txt"), "synthetic-screen-pair\n").unwrap();
    let home = root.join("codex-home");
    let mut owner = SupervisorConfig::new(home.clone());
    owner.home_mode = HomeMode::Chatgpt;
    drop(LocalHome::reserve(&owner).unwrap());
    let config_text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        format!("{config_text}\n[codex]\nhome = '{}'\n", home.display()),
    )
    .unwrap();
    home.join("auth.json")
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge and local TLS tools"]
async fn t3_embedded_device_code_signin_reopens_the_exclusive_home() {
    let root = tempfile::tempdir().unwrap();
    let auth = operator_config(root.path());
    let (issuer, tls) = Issuer::bind_tls(root.path()).await;
    let config = tls::configure_ca(root.path(), &tls.certificate);
    let managed = managed_backend(auth.parent().unwrap()).await;
    let mut process = Process::spawn(&mut issuer.bridge(root.path(), "signin"));
    let prompt = issuer.prompt(&mut process).await;
    let address = signin_screen(&mut process).await;
    let mut screen = bridge_wire_screen::stream(&address.to_string()).await;
    assert_eq!(
        bridge_wire_screen::state(&mut screen).await,
        json!({"state":"ready","message":prompt})
    );
    let poll = issuer.poll_login(&mut process).await;
    assert!(!auth.exists());
    let mut busy = Process::spawn(&mut issuer.bridge(root.path(), "status"));
    busy.collect(2).await;
    assert_eq!(
        busy.stderr().await,
        "echo-bridge: codex.home: private ownership unavailable\n"
    );
    assert_eq!(busy.lines.next_line().await.unwrap(), None);
    let grant = issuer.exchange(poll, &mut process).await;
    assert_eq!(process.line().await, "signed in");
    process.collect(0).await;
    assert_eq!(process.stderr().await, "");
    assert_eq!(process.lines.next_line().await.unwrap(), None);
    voice_entry::screen_ended(&mut screen).await;
    let before = std::fs::read(&auth).unwrap();
    let saved: Value = serde_json::from_slice(&before).unwrap();
    for key in ["id_token", "access_token", "refresh_token"] {
        assert_eq!(saved["tokens"][key], grant[key]);
    }
    let mut status = Process::spawn(&mut issuer.bridge(root.path(), "status"));
    assert_eq!(status.line().await, "mode: chatgpt");
    assert_eq!(status.line().await, "account: ****");
    assert_eq!(status.line().await, "expires: n/a");
    status.collect(0).await;
    assert_eq!(status.stderr().await, "");
    assert_eq!(status.lines.next_line().await.unwrap(), None);
    assert_eq!(std::fs::read(&auth).unwrap(), before);
    assert_eq!(
        std::fs::read_to_string(root.path().join("bridge.toml")).unwrap(),
        config
    );
    assert!(!root.path().join("credential").exists());
    issuer.assert_no_extra_requests().await;
    tls.close().await;
    managed.abort();
    assert!(managed.await.unwrap_err().is_cancelled());
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge and local TLS tools"]
async fn t3_embedded_device_code_signin_rejects_untrusted_or_unreadable_ca() {
    let root = tempfile::tempdir().unwrap();
    let auth = operator_config(root.path());
    let (issuer, tls) = Issuer::bind_tls(root.path()).await;
    let base = std::fs::read(root.path().join("bridge.toml")).unwrap();
    refused_ca(root.path(), &issuer, "authorization", 1).await;

    let other = tempfile::tempdir().unwrap();
    let unrelated = tls::certificate(other.path()).await;
    tls::configure_ca(root.path(), &unrelated);
    refused_ca(root.path(), &issuer, "authorization", 1).await;

    for (name, payload) in [("missing.pem", None), ("invalid.pem", Some("invalid test PEM"))] {
        std::fs::write(root.path().join("bridge.toml"), &base).unwrap();
        let path = root.path().join(name);
        if let Some(payload) = payload {
            std::fs::write(&path, payload).unwrap();
        }
        tls::configure_ca(root.path(), &path);
        refused_ca(root.path(), &issuer, "codex.ca_file: unavailable", 2).await;
    }
    assert!(!auth.exists());
    issuer.assert_no_extra_requests().await;
    tls.close().await;
}

async fn refused_ca(root: &Path, issuer: &Issuer, diagnostic: &str, code: i32) {
    let mut process = Process::spawn(&mut issuer.bridge(root, "signin"));
    process.collect(code).await;
    assert_eq!(process.lines.next_line().await.unwrap(), None);
    assert_eq!(process.stderr().await, format!("echo-bridge: {diagnostic}\n"));
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_device_code_signin_refusal_keeps_existing_auth() {
    let root = tempfile::tempdir().unwrap();
    let auth = operator_config(root.path());
    let prior = b"synthetic prior state";
    std::fs::write(&auth, prior).unwrap();
    let issuer = Issuer::bind().await;
    let mut process = Process::spawn(&mut issuer.bridge(root.path(), "signin"));
    let prompt = issuer.prompt(&mut process).await;
    let mut events = bridge_wire_screen::ScreenEvents::connect(signin_screen(&mut process).await.port()).await;
    assert_eq!(
        events.next("waiting for the device-code prompt").await.unwrap(),
        Some(json!({"seq":1,"state":{"state":"ready","message":prompt}}))
    );
    let poll = issuer.poll_login(&mut process).await;
    issuer.refuse(poll).await;
    assert_eq!(
        events.next("waiting for the relink error").await.unwrap(),
        Some(json!({"seq":2,"state":{"state":"error","relink":true,
            "message":"Run echo-bridge signin with your config, then restart the bridge."}}))
    );
    assert_eq!(events.next("waiting for screen release").await.unwrap(), None);
    process.collect(1).await;
    assert_eq!(process.stderr().await, "echo-bridge: authorization\n");
    assert_eq!(process.lines.next_line().await.unwrap(), None);
    assert_eq!(std::fs::read(&auth).unwrap(), prior);
    issuer.assert_no_extra_requests().await;
}
