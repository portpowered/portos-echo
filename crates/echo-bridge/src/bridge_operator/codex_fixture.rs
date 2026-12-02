use super::*;
use echo_codex::{
    codex_io::{LocalFuture, LocalProgress, LocalTransport},
    codex_protocol::{Message, decode_value},
    codex_rpc::RpcError,
    codex_supervisor::{HomeMode, LocalGeneration, LocalHome, LocalLauncher, Supervisor, SupervisorConfig},
};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

pub(super) struct Fixture {
    pub directory: tempfile::TempDir,
    pub home: PathBuf,
    pub screen: std::net::SocketAddr,
    lifecycle: Arc<Lifecycle>,
}

impl Fixture {
    pub fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().join("home");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let screen = listener.local_addr().unwrap();
        drop(listener);
        let fixture = Self {
            directory,
            home,
            screen,
            lifecycle: Arc::default(),
        };
        fixture.configure();
        fixture
    }

    fn configure(&self) {
        let path = self.directory.path();
        bridge_wire_auth::config(path, "chatgpt", "");
        std::fs::write(path.join("screen-token"), "synthetic-screen-pair").unwrap();
        let text = std::fs::read_to_string(path.join("bridge.toml"))
            .unwrap()
            .replace(
                "credentials/screen-pairing.txt",
                &path.join("screen-token").display().to_string(),
            )
            .replace("127.0.0.1:0", &self.screen.to_string());
        std::fs::write(
            path.join("bridge.toml"),
            format!("{text}\n[codex]\nhome = '{}'\n", self.home.display()),
        )
        .unwrap();
    }

    pub fn owner(&self) -> Supervisor {
        let mut config = SupervisorConfig::new(PathBuf::new(), self.home.clone());
        config.home_mode = HomeMode::Chatgpt;
        Supervisor::new_local(config, Launcher(self.lifecycle.clone())).unwrap()
    }

    pub fn assert_released(&self, generations: usize) {
        assert_eq!(self.lifecycle.started.load(Ordering::SeqCst), generations);
        assert_eq!(self.lifecycle.joined.load(Ordering::SeqCst), generations);
        drop(self.owner());
    }
}

#[derive(Default)]
struct Lifecycle {
    started: AtomicUsize,
    joined: AtomicUsize,
}

struct Launcher(Arc<Lifecycle>);

impl LocalLauncher for Launcher {
    fn launch(&self, _: &SupervisorConfig, home: LocalHome) -> Box<dyn LocalGeneration> {
        self.0.started.fetch_add(1, Ordering::SeqCst);
        Box::new(Generation {
            _home: home,
            lifecycle: self.0.clone(),
        })
    }
}

struct Generation {
    _home: LocalHome,
    lifecycle: Arc<Lifecycle>,
}

impl LocalGeneration for Generation {
    fn ready(&mut self) -> LocalFuture<'_, Box<dyn LocalTransport>> {
        Box::pin(async { Ok(Box::new(Transport::default()) as Box<dyn LocalTransport>) })
    }

    fn shutdown(&mut self) -> LocalFuture<'_, ()> {
        Box::pin(async {
            tokio::task::yield_now().await;
            self.lifecycle.joined.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }
}

#[derive(Default)]
struct Transport(std::collections::VecDeque<Message>);

impl LocalTransport for Transport {
    fn step<'a>(&'a mut self, outgoing: Option<&'a Value>) -> LocalFuture<'a, LocalProgress> {
        Box::pin(async move {
            if let Some(request) = outgoing {
                assert_eq!(request["method"], "account/login/start");
                assert_eq!(request["params"], json!({"type":"chatgptDeviceCode"}));
                self.0.push_back(decode_value(json!({"id":request["id"], "result":{
                    "type":"chatgptDeviceCode", "loginId":"local-login", "userCode":"TEST-CODE",
                    "verificationUrl":"http://127.0.0.1:12345/verify"
                }}))?);
                self.0
                    .push_back(decode_value(json!({"method":"account/login/completed", "params":{
                        "loginId":"foreign-login", "success":true
                    }}))?);
                Ok(LocalProgress::Sent)
            } else if let Some(event) = self.0.pop_front() {
                Ok(LocalProgress::Received(event))
            } else {
                std::future::pending::<Result<LocalProgress, RpcError>>().await
            }
        })
    }
}
