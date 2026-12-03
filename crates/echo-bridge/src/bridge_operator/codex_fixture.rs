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
use tokio::sync::Notify;

#[derive(Clone, Copy)]
pub(super) enum Completion {
    Success,
    Refused,
    Disconnected,
}

pub(super) struct Login {
    pub browser: bool,
    pub outcome: Completion,
    pub waiting: Notify,
    pub complete: Notify,
}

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
        self.owner_with_login(None)
    }

    pub fn owner_with_login(&self, login: Option<Arc<Login>>) -> Supervisor {
        let mut config = SupervisorConfig::new(PathBuf::new(), self.home.clone());
        config.home_mode = HomeMode::Chatgpt;
        Supervisor::new_local(config, Launcher(self.lifecycle.clone(), login)).unwrap()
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

struct Launcher(Arc<Lifecycle>, Option<Arc<Login>>);

impl LocalLauncher for Launcher {
    fn launch(&self, _: &SupervisorConfig, home: LocalHome) -> Box<dyn LocalGeneration> {
        self.0.started.fetch_add(1, Ordering::SeqCst);
        Box::new(Generation {
            _home: home,
            lifecycle: self.0.clone(),
            login: self.1.clone(),
        })
    }
}

struct Generation {
    _home: LocalHome,
    lifecycle: Arc<Lifecycle>,
    login: Option<Arc<Login>>,
}

impl LocalGeneration for Generation {
    fn ready(&mut self) -> LocalFuture<'_, Box<dyn LocalTransport>> {
        Box::pin(async {
            Ok(Box::new(Transport {
                incoming: Default::default(),
                login: self.login.clone(),
            }) as Box<dyn LocalTransport>)
        })
    }

    fn shutdown(&mut self) -> LocalFuture<'_, ()> {
        Box::pin(async {
            tokio::task::yield_now().await;
            self.lifecycle.joined.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }
}

struct Transport {
    incoming: std::collections::VecDeque<Message>,
    login: Option<Arc<Login>>,
}

impl LocalTransport for Transport {
    fn step<'a>(&'a mut self, outgoing: Option<&'a Value>) -> LocalFuture<'a, LocalProgress> {
        Box::pin(async move {
            if let Some(request) = outgoing {
                assert_eq!(request["method"], "account/login/start");
                let result = if self.login.as_ref().is_some_and(|login| login.browser) {
                    json!({"type":"chatgpt", "loginId":"local-login", "authUrl":"http://127.0.0.1:12345/authorize"})
                } else {
                    json!({"type":"chatgptDeviceCode", "loginId":"local-login", "userCode":"TEST-CODE",
                        "verificationUrl":"http://127.0.0.1:12345/verify"})
                };
                assert_eq!(request["params"], json!({"type":result["type"]}));
                self.incoming
                    .push_back(decode_value(json!({"id":request["id"], "result":result}))?);
                self.incoming.push_back(completion("foreign-login", true)?);
                Ok(LocalProgress::Sent)
            } else if let Some(event) = self.incoming.pop_front() {
                Ok(LocalProgress::Received(event))
            } else if let Some(login) = &self.login {
                login.waiting.notify_one();
                login.complete.notified().await;
                let outcome = login.outcome;
                self.login = None;
                match outcome {
                    Completion::Success => Ok(LocalProgress::Received(completion("local-login", true)?)),
                    Completion::Refused => Ok(LocalProgress::Received(completion("local-login", false)?)),
                    Completion::Disconnected => Err(RpcError::Disconnected),
                }
            } else {
                std::future::pending().await
            }
        })
    }
}

fn completion(login_id: &str, success: bool) -> Result<Message, RpcError> {
    decode_value(json!({"method":"account/login/completed", "params":{
        "loginId":login_id, "success":success
    }}))
}
