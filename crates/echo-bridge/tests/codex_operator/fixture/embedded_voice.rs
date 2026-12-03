//! Configured voice CLI with a real embedded generation and an isolated home.
use super::*;
use tokio::net::TcpListener;

const NOMINATED_KEY: &str = "synthetic-nominated-key";

pub(in crate::codex_operator) struct EmbeddedVoice {
    directory: tempfile::TempDir,
    pub satellite: TcpListener,
    origin: String,
    provider: tokio::task::JoinHandle<()>,
    owner: SupervisorConfig,
    auth: Option<Vec<u8>>,
}

impl EmbeddedVoice {
    pub async fn new(mode: LiveMode) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let satellite = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let provider = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let origin = format!("http://{}", provider.local_addr().unwrap());
        let provider = tokio::spawn(super::super::embedded_signin::refuse_proxy(provider));

        let home = root.join("codex-home");
        let mut owner = SupervisorConfig::new(PathBuf::new(), home.clone());
        let (mode_name, auth) = match mode {
            LiveMode::Chatgpt => {
                owner.home_mode = HomeMode::Chatgpt;
                ("chatgpt", Some(chatgpt_auth()))
            }
            LiveMode::ApiKey => {
                owner.home_mode = HomeMode::ApiKey;
                std::fs::write(root.join("credential"), format!("{NOMINATED_KEY}\n")).unwrap();
                ("api_key", None)
            }
        };
        owner.credential_source = Some(root.join("credential"));
        let lease = LocalHome::reserve(&owner).unwrap();
        if let Some(auth) = &auth {
            std::fs::write(lease.path().join("auth.json"), auth).unwrap();
        }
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
            owner,
            auth,
        }
    }

    pub fn root(&self) -> &Path {
        self.directory.path()
    }

    pub fn command(&self) -> Command {
        self.command_from(Path::new(env!("CARGO_BIN_EXE_echo-bridge")))
    }

    pub fn command_from(&self, executable: &Path) -> Command {
        let mut command = Command::new(executable);
        command
            .kill_on_drop(true)
            .current_dir(self.root())
            .args([
                "--config",
                "bridge.toml",
                "--trace",
                "trace",
                "--health-listen",
                "127.0.0.1:0",
            ])
            .args(["--live-loopback", &self.origin, "--model-loopback", &self.origin]);
        command
            .env_clear()
            .env("HOME", self.root())
            .env("CODEX_REFRESH_TOKEN_URL_OVERRIDE", format!("{}/token", self.origin))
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
            command.env(key, &self.origin);
        }
        command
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
}

impl Drop for EmbeddedVoice {
    fn drop(&mut self) {
        self.provider.abort();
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

fn chatgpt_auth() -> Vec<u8> {
    let token = bridge_wire_auth::token();
    serde_json::to_vec(&json!({
        "auth_mode":"chatgpt", "OPENAI_API_KEY":null,
        "tokens":{"id_token":token,"access_token":token,"refresh_token":"synthetic-refresh",
            "account_id":"synthetic-account-1234"},
        "last_refresh":"2099-01-01T00:00:00Z"
    }))
    .unwrap()
}
