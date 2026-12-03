use super::*;
use crate::bridge_operator::codex_host::TEST_LAUNCHER;
use echo_codex::codex_supervisor::{HomeMode, LocalHome, Supervisor, SupervisorConfig};
use std::future::Future;
use tokio::net::TcpStream;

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

    pub fn config(&self, url: &str) -> echo_config::BridgeConfig {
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
        let server = &mut config.mcp.server[0];
        server.url = url.into();
        server.auth = echo_config::McpAuth::None;
        server.bearer_file = None;
        server.allow_tools = ["test.echo", "test.wait", "test.requires_approval", "ui.show_emotion"]
            .map(String::from)
            .to_vec();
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

pub(super) fn trace(path: &Path) -> Vec<Value> {
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => panic!("read tool fixture trace: {error}"),
    };
    contents
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

pub(super) async fn screen_address(path: &Path, generation: usize) -> SocketAddr {
    loop {
        if let Some(row) = trace(path)
            .into_iter()
            .filter(|row| row["event"] == "screen.listening")
            .nth(generation)
        {
            let address: SocketAddr = row["address"].as_str().unwrap().parse().unwrap();
            assert!(address.ip().is_loopback());
            return address;
        }
        tokio::task::yield_now().await;
    }
}

pub(super) type Screen = Lines<BufReader<TcpStream>>;

pub(super) async fn ready(address: SocketAddr) -> Screen {
    let mut socket = TcpStream::connect(address).await.unwrap();
    socket
        .write_all(b"GET /events?token=synthetic-screen-pair HTTP/1.1\r\nHost: local\r\n\r\n")
        .await
        .unwrap();
    let mut lines = BufReader::new(socket).lines();
    assert_eq!(lines.next_line().await.unwrap().unwrap(), "HTTP/1.1 200 OK");
    loop {
        if screen_state(&mut lines).await == json!({"state":"ready","message":"Echo Live ready"}) {
            return lines;
        }
    }
}

pub(super) async fn screen_state(lines: &mut Screen) -> Value {
    loop {
        let line = lines.next_line().await.unwrap().expect("paired screen remained open");
        if let Some(data) = line.strip_prefix("data: ") {
            return serde_json::from_str::<Value>(data).unwrap()["state"].clone();
        }
    }
}
