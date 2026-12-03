use super::*;
use crate::bridge_operator::codex_host::TEST_LAUNCHER;
use echo_codex::codex_supervisor::{HomeMode, LocalHome, Supervisor, SupervisorConfig};
use std::future::Future;

pub(super) struct Fixture {
    pub directory: tempfile::TempDir,
    pub peer: Arc<Peer>,
}

impl Fixture {
    pub fn new(scenario: Scenario) -> Self {
        Self {
            directory: tempfile::tempdir().unwrap(),
            peer: Arc::new(Peer::new(scenario)),
        }
    }

    fn home(&self) -> PathBuf {
        self.directory.path().join("codex-home")
    }

    pub fn config(&self, url: Option<&str>) -> echo_config::BridgeConfig {
        let root = self.directory.path();
        let input = include_str!("../../../../../../examples/bridge.example.toml");
        let mut config = echo_config::BridgeConfig::from_toml_str(input).unwrap();
        config.codex.home = Some(self.home());
        config.screen.listen = ([127, 0, 0, 1], 0).into();
        config.screen.pairing_token_file = root.join("screen-token");
        std::fs::write(&config.screen.pairing_token_file, "synthetic-screen-pair\n").unwrap();
        config.audit.log_dir = root.join("audit");
        config.wake_earcon = false;
        config.voice.session_listen_seconds = 3;
        if let Some(url) = url {
            let server = &mut config.mcp.server[0];
            server.url = url.into();
            server.auth = echo_config::McpAuth::None;
            server.bearer_file = None;
            server.allow_tools = ["test.echo", "test.wait", "test.requires_approval", "ui.show_emotion"]
                .map(String::from)
                .to_vec();
        } else {
            config.mcp.server.clear();
        }
        config
    }

    pub async fn launch<T>(&self, work: impl Future<Output = T>) -> T {
        let peer = self.peer.clone();
        TEST_LAUNCHER
            .scope(
                Box::new(move |config| Supervisor::new_local(config, Launcher(peer.clone()))),
                work,
            )
            .await
    }

    pub fn released(&self, generations: usize) {
        assert_eq!(self.peer.started.load(Ordering::SeqCst), generations);
        assert_eq!(self.peer.joined.load(Ordering::SeqCst), generations);
        let mut config = SupervisorConfig::new(PathBuf::new(), self.home());
        config.home_mode = HomeMode::Chatgpt;
        drop(LocalHome::reserve(&config).unwrap());
    }
}
