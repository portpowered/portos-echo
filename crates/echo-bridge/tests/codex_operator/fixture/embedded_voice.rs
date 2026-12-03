//! Configured voice CLI with a real embedded generation and an isolated home.
use super::super::embedded_signin::{ACCOUNT, managed_backend};
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use echo_codex::codex_supervisor::{HomeMode, LocalHome, SupervisorConfig};
use echo_config::LiveMode;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use tokio::net::TcpListener;

const NOMINATED_KEY: &str = "synthetic-nominated-key";

pub(in crate::codex_operator) struct EmbeddedVoice {
    directory: tempfile::TempDir,
    pub satellite: TcpListener,
    origin: String,
    provider: tokio::task::JoinHandle<()>,
    managed: Option<tokio::task::JoinHandle<()>>,
    owner: SupervisorConfig,
    auth: Option<Vec<u8>>,
    refreshes: Arc<AtomicUsize>,
    refresh_reply: Arc<Mutex<Option<Value>>>,
}

impl EmbeddedVoice {
    pub async fn new(mode: LiveMode) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let satellite = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let provider = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let origin = loopback_origin(provider.local_addr().unwrap().port());
        let refreshes = Arc::new(AtomicUsize::new(0));
        let refresh_reply = Arc::new(Mutex::new(None));
        let provider = tokio::spawn(serve(provider, refreshes.clone(), refresh_reply.clone()));

        let home = root.join("codex-home");
        let mut owner = SupervisorConfig::new(PathBuf::new(), home.clone());
        let (mode_name, auth) = match mode {
            LiveMode::Chatgpt => {
                owner.home_mode = HomeMode::Chatgpt;
                ("chatgpt", Some(chatgpt_auth(false)))
            }
            LiveMode::ApiKey => {
                owner.home_mode = HomeMode::ApiKey;
                std::fs::write(root.join("credential"), format!("{NOMINATED_KEY}\n")).unwrap();
                ("api_key", None)
            }
        };
        owner.credential_source = Some(root.join("credential"));
        let lease = LocalHome::reserve(&owner).unwrap();
        let managed = if let Some(auth) = &auth {
            std::fs::write(lease.path().join("auth.json"), auth).unwrap();
            Some(managed_backend(lease.path()).await)
        } else {
            None
        };
        drop(lease);
        bridge_wire_auth::config(root, mode_name, "");
        std::fs::create_dir(root.join("credentials")).unwrap();
        std::fs::write(root.join("credentials/screen-pairing.txt"), "synthetic-screen-pair\n").unwrap();
        configure(root, &home, satellite.local_addr().unwrap().port());
        Self {
            directory,
            satellite,
            origin,
            provider,
            managed,
            owner,
            auth,
            refreshes,
            refresh_reply,
        }
    }

    pub fn root(&self) -> &Path {
        self.directory.path()
    }

    pub fn home(&self) -> &Path {
        &self.owner.codex_home
    }

    pub fn lease(&self, mode: HomeMode) -> Result<LocalHome, echo_codex::codex_supervisor::ProcessError> {
        let mut owner = SupervisorConfig::new(PathBuf::new(), self.home().to_path_buf());
        owner.home_mode = mode;
        owner.credential_source.clone_from(&self.owner.credential_source);
        LocalHome::reserve(&owner)
    }

    pub(in crate::codex_operator) async fn invoke(&self, args: &[&str], code: i32, stdout: &str, stderr: &str) {
        let mut command = self.operator_command(args);
        super::super::assert_cli(&mut command, code, stdout, stderr).await;
    }

    pub(in crate::codex_operator) fn operator_command(&self, args: &[&str]) -> Command {
        let mut command = bridge_wire_auth::command(self.root(), args);
        self.isolate(&mut command);
        command
    }

    pub fn command(&self) -> Command {
        self.command_from(Path::new(env!("CARGO_BIN_EXE_echo-bridge")))
    }

    pub fn command_from(&self, executable: &Path) -> Command {
        self.configured_command(executable, &self.origin, &self.origin, "127.0.0.1:0")
    }

    pub fn command_with_model(&self, model: &str) -> Command {
        self.configured_command(
            Path::new(env!("CARGO_BIN_EXE_echo-bridge")),
            &self.origin,
            model,
            "127.0.0.1:0",
        )
    }

    pub fn command_with_provider(&self, origin: &str) -> Command {
        self.configured_command(
            Path::new(env!("CARGO_BIN_EXE_echo-bridge")),
            origin,
            origin,
            "127.0.0.1:0",
        )
    }

    pub fn command_with_health(&self, health: std::net::SocketAddr) -> Command {
        self.configured_command(
            Path::new(env!("CARGO_BIN_EXE_echo-bridge")),
            &self.origin,
            &self.origin,
            &health.to_string(),
        )
    }

    fn configured_command(&self, executable: &Path, origin: &str, model: &str, health: &str) -> Command {
        let mut command = Command::new(executable);
        command
            .kill_on_drop(true)
            .current_dir(self.root())
            .args(["--config", "bridge.toml", "--trace", "trace", "--health-listen", health])
            .args(["--live-loopback", origin, "--model-loopback", model]);
        self.isolate_at(&mut command, origin);
        command
    }

    fn isolate(&self, command: &mut Command) {
        self.isolate_at(command, &self.origin);
    }

    fn isolate_at(&self, command: &mut Command, origin: &str) {
        command
            .env_clear()
            .env("HOME", self.root())
            .env("CODEX_REFRESH_TOKEN_URL_OVERRIDE", format!("{origin}/token"))
            .env("NO_PROXY", "127.0.0.1")
            .env("no_proxy", "127.0.0.1");
        for key in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            command.env(key, origin);
        }
    }

    pub fn assert_released(&self) {
        let lease = LocalHome::reserve(&self.owner).unwrap();
        let path = lease.path().join("auth.json");
        if let Some(auth) = &self.auth {
            assert!(std::fs::read(path).unwrap() == *auth, "ChatGPT store changed");
        } else {
            let stored: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            assert!(
                stored["OPENAI_API_KEY"] == NOMINATED_KEY,
                "API admission did not use the nominated key"
            );
            assert!(
                std::fs::read_to_string(self.root().join("credential")).unwrap() == format!("{NOMINATED_KEY}\n"),
                "nominated source changed"
            );
        }
    }

    pub fn assert_owned(&self) {
        assert!(matches!(
            LocalHome::reserve(&self.owner),
            Err(echo_codex::codex_supervisor::ProcessError::PrivateHome)
        ));
    }

    pub fn replace_auth(&self, auth: Option<&[u8]>) {
        let lease = LocalHome::reserve(&self.owner).unwrap();
        let path = lease.path().join("auth.json");
        match auth {
            Some(auth) => std::fs::write(path, auth).unwrap(),
            None => std::fs::remove_file(path).unwrap(),
        }
    }

    pub fn assert_auth(&self, expected: Option<&[u8]>) {
        let lease = LocalHome::reserve(&self.owner).unwrap();
        let path = lease.path().join("auth.json");
        if let Some(expected) = expected {
            assert!(std::fs::read(path).unwrap() == expected, "rejected auth store changed");
        } else {
            assert!(!path.exists());
        }
    }

    pub fn assert_unadmitted(&self) {
        self.assert_auth(self.auth.as_deref());
    }

    pub(in crate::codex_operator) fn assert_issued_auth(&self, issued: &Value) {
        let lease = LocalHome::reserve(&self.owner).unwrap();
        let auth: Value = serde_json::from_slice(&std::fs::read(lease.path().join("auth.json")).unwrap()).unwrap();
        for field in ["id_token", "access_token", "refresh_token"] {
            assert!(
                auth["tokens"][field] == issued[field],
                "saved {field} differs from issuer response"
            );
        }
    }

    pub fn restore_auth(&self) {
        self.replace_auth(self.auth.as_deref());
    }

    pub fn refreshes(&self) -> usize {
        self.refreshes.load(Ordering::SeqCst)
    }

    pub fn accept_refresh(&self, reply: Value) {
        *self.refresh_reply.lock().unwrap() = Some(reply);
    }

    pub async fn ready_socket(&self, process: &mut Process) -> tokio::net::TcpStream {
        let accepted = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::select! {
                accepted = self.satellite.accept() => accepted.map(|(stream, _)| stream).map_err(|error| error.to_string()),
                status = process.child.wait() => Err(format!("bridge exited before device admission: {status:?}; {}", process.stderr().await)),
            }
        })
        .await
        .map_err(|_| format!("missing Wyoming connection on embedded startup: {:?}", self.trace_events()))
        .unwrap();
        accepted.unwrap()
    }

    pub fn trace_events(&self) -> Vec<Value> {
        let path = self.root().join("trace");
        if !path.is_file() {
            return vec![];
        }
        trace(&path).into_iter().map(|row| row["event"].clone()).collect()
    }
}

pub(in crate::codex_operator) fn loopback_origin(port: u16) -> String {
    let base = "http://127.0.0.1";
    format!("{base}:{port}")
}

impl Drop for EmbeddedVoice {
    fn drop(&mut self) {
        self.provider.abort();
        if let Some(managed) = &self.managed {
            managed.abort();
        }
    }
}

fn configure(root: &Path, home: &Path, port: u16) {
    super::super::voice_entry::configure_root(root, port);
    let path = root.join("bridge.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        path,
        format!("{text}\n[codex]\nlaunch = 'embedded'\nhome = '{}'\n", home.display()),
    )
    .unwrap();
}

pub(in crate::codex_operator) fn chatgpt_auth(expired: bool) -> Vec<u8> {
    let (exp, last_refresh) = if expired {
        (1, "2000-01-01T00:00:00Z")
    } else {
        (4_000_000_000_u64, "2099-01-01T00:00:00Z")
    };
    let claims = json!({"exp":exp,"email":"local@example.invalid",
        "https://api.openai.com/auth":{"chatgpt_account_id":ACCOUNT,"chatgpt_plan_type":"plus"}}); // lint-rules: allow-literal inert synthetic JWT claim key
    let token = format!("e30.{}.synthetic", URL_SAFE_NO_PAD.encode(claims.to_string()));
    serde_json::to_vec(&json!({
        "auth_mode":"chatgpt", "OPENAI_API_KEY":null,
        "tokens":{"id_token":token,"access_token":token,"refresh_token":"synthetic-refresh",
            "account_id":ACCOUNT},
        "last_refresh":last_refresh
    }))
    .unwrap()
}

async fn serve(listener: TcpListener, refreshes: Arc<AtomicUsize>, refresh_reply: Arc<Mutex<Option<Value>>>) {
    loop {
        let (mut stream, _) = listener.accept().await.unwrap();
        let request = bridge_wire_auth::request(&mut stream).await;
        let (status, payload) = if request.lines().next() == Some("POST /token HTTP/1.1") {
            refreshes.fetch_add(1, Ordering::SeqCst);
            match refresh_reply.lock().unwrap().take() {
                Some(reply) => ("200 OK", reply.to_string()),
                None => (
                    "400 Bad Request",
                    r#"{"error":"invalid_grant","error_description":"synthetic-provider-private-detail"}"#.into(),
                ),
            }
        } else {
            ("403 Forbidden", String::new())
        };
        let _ = stream
            .write_all(format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            ).as_bytes())
            .await;
    }
}
