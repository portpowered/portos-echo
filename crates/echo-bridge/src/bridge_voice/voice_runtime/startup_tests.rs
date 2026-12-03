//! T3 configured startup with typed Codex generations, a paused clock and loopback presentation.
use super::Clock;
use crate::{Error, bridge_operator::codex_host::TEST_LAUNCHER, bridge_voice::Configured};
use echo_codex::{
    codex_io::{LocalFuture, LocalProgress, LocalTransport},
    codex_protocol::{Message, decode_value},
    codex_supervisor::{HomeMode, LocalGeneration, LocalHome, LocalLauncher, Supervisor, SupervisorConfig},
};
use echo_config::BridgeConfig;
use echo_core_api::{Clock as _, SystemClock};
use echo_link::fake::{Command, FakeConnector, Observer};
use serde_json::{Value, json};
use std::{
    io::ErrorKind,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpSocket, TcpStream},
    sync::{Notify, oneshot},
};

const AUTH: &[u8] = b"synthetic unchanged startup credentials";
const CONNECTED: [Command; 4] = [Command::Connect, Command::Capture, Command::Probe, Command::Close];

#[path = "device_tests/mod.rs"]
mod device_tests;

#[derive(Clone, Copy)]
enum Reply {
    Chatgpt,
    ApiKey,
    SignedOut,
    Rejected(&'static str),
    DiscoveryTimeout,
    DiscoveryUnauthorized,
    Probe(SocketAddr),
    Held,
}

struct Backend {
    reply: Mutex<Reply>,
    probes: Mutex<Vec<Result<(), ErrorKind>>>,
    account_read: Notify,
    started: AtomicUsize,
    joined: AtomicUsize,
    voice_catalogs: AtomicUsize,
}

impl Backend {
    fn new(reply: Reply) -> Arc<Self> {
        Arc::new(Self {
            reply: Mutex::new(reply),
            probes: Mutex::default(),
            account_read: Notify::new(),
            started: AtomicUsize::new(0),
            joined: AtomicUsize::new(0),
            voice_catalogs: AtomicUsize::new(0),
        })
    }

    async fn scope<T>(self: &Arc<Self>, work: impl std::future::Future<Output = T>) -> T {
        let backend = self.clone();
        TEST_LAUNCHER
            .scope(
                Box::new(move |config| Supervisor::new_local(config, Launcher(backend.clone()))),
                work,
            )
            .await
    }

    async fn read(&self, id: &Value) -> Option<Value> {
        self.account_read.notify_one();
        let reply = *self.reply.lock().unwrap();
        let account = match reply {
            Reply::Chatgpt => chatgpt(),
            Reply::ApiKey => json!({"type":"apiKey"}),
            Reply::SignedOut => Value::Null,
            Reply::Rejected(reason) => {
                return Some(json!({"id":id,"error":{
                    "code":-32000,"message":"synthetic private error","data":{"reason":reason}
                }}));
            }
            Reply::DiscoveryTimeout => return Some(discovery(id, "workspace routing discovery timed out")),
            Reply::DiscoveryUnauthorized => {
                return Some(discovery(id, "workspace routing discovery unauthorized (401)"));
            }
            Reply::Probe(address) => {
                let outcome = TcpStream::connect(address)
                    .await
                    .map(drop)
                    .map_err(|error| error.kind());
                self.probes.lock().unwrap().push(outcome);
                if outcome.is_err() {
                    return Some(discovery(id, "workspace routing discovery failed"));
                }
                chatgpt()
            }
            Reply::Held => return None,
        };
        Some(json!({"id":id,"result":{"account":account,"requiresOpenaiAuth":true}}))
    }
}

fn chatgpt() -> Value {
    json!({"type":"chatgpt","email":"synthetic@example.invalid","planType":"synthetic"})
}

fn discovery(id: &Value, message: &str) -> Value {
    json!({"id":id,"error":{"code":-32603,"message":message,"data":"synthetic-private-detail"}})
}

struct Launcher(Arc<Backend>);

impl LocalLauncher for Launcher {
    fn launch(&self, _: &SupervisorConfig, home: LocalHome) -> Box<dyn LocalGeneration> {
        self.0.started.fetch_add(1, Ordering::SeqCst);
        Box::new(Generation {
            backend: self.0.clone(),
            _home: home,
        })
    }
}

struct Generation {
    backend: Arc<Backend>,
    _home: LocalHome,
}

impl LocalGeneration for Generation {
    fn ready(&mut self) -> LocalFuture<'_, Box<dyn LocalTransport>> {
        Box::pin(async { Ok(Box::new(Transport(self.backend.clone(), None)) as Box<dyn LocalTransport>) })
    }

    fn shutdown(&mut self) -> LocalFuture<'_, ()> {
        Box::pin(async {
            tokio::task::yield_now().await;
            self.backend.joined.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }
}

struct Transport(Arc<Backend>, Option<Message>);

impl LocalTransport for Transport {
    fn step<'a>(&'a mut self, outgoing: Option<&'a Value>) -> LocalFuture<'a, LocalProgress> {
        Box::pin(async move {
            if let Some(request) = outgoing {
                let id = &request["id"];
                let response = match request["method"].as_str().unwrap() {
                    "account/read" => {
                        assert_eq!(request["params"], json!({"refreshToken":false}));
                        self.0.read(id).await
                    }
                    "thread/realtime/listVoices" => {
                        self.0.voice_catalogs.fetch_add(1, Ordering::SeqCst);
                        Some(json!({"id":id,"result":{"voices":{"v3":["maple"]}}}))
                    }
                    method => panic!("unexpected startup method {method}"),
                };
                self.1 = response.map(decode_value).transpose()?;
                Ok(LocalProgress::Sent)
            } else if let Some(reply) = self.1.take() {
                Ok(LocalProgress::Received(reply))
            } else {
                std::future::pending().await
            }
        })
    }
}

struct Fixture {
    trace: PathBuf,
    observer: Observer,
    backend: Arc<Backend>,
}

impl Fixture {
    fn rows(&self) -> Vec<Value> {
        let trace = match std::fs::read_to_string(&self.trace) {
            Ok(trace) => trace,
            Err(error) if error.kind() == ErrorKind::NotFound => return Vec::new(),
            Err(error) => panic!("read startup trace: {error}"),
        };
        trace.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
    }

    async fn until(&self, event: &str, count: usize) -> Vec<Value> {
        let ceiling = SystemClock.now().monotonic + Duration::from_secs(8);
        loop {
            let rows: Vec<_> = self.rows().into_iter().filter(|row| row["event"] == event).collect();
            if rows.len() >= count {
                return rows;
            }
            assert!(
                SystemClock.now().monotonic < ceiling,
                "waiting for {event}: {:?}",
                self.rows()
            );
            tokio::task::yield_now().await;
        }
    }

    async fn health(&self) -> Value {
        let started = self.until("bridge.started", 1).await;
        let address: SocketAddr = started[0]["health_addr"].as_str().unwrap().parse().unwrap();
        assert!(address.ip().is_loopback());
        let mut url = reqwest::Url::parse("http://127.0.0.1/healthz").unwrap();
        url.set_port(Some(address.port())).unwrap();
        reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(url)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn waiting(&self, attempt: usize) {
        let rows = self.until("bridge.recovering", attempt).await;
        let retry = &rows[attempt - 1];
        assert_eq!(retry["attempt"], attempt);
        assert_eq!(retry["delay_ms"], 1000 * (1 << (attempt - 1)));
        let state = self.health().await;
        assert_eq!(state["relink_required"], false);
        assert_eq!(state["startup_waiting_reason"], "dependency_unavailable");
        assert_eq!(state["wyoming"], "connecting");
        assert_eq!(count(&self.rows(), "bridge.ready"), 0);
        assert_eq!(count(&self.rows(), "auth.relink_required"), 0);
        assert!(self.observer.commands().is_empty());
        assert_eq!(self.backend.joined.load(Ordering::SeqCst), attempt);
    }

    async fn ready(&self) {
        self.until("bridge.ready", 1).await;
        let state = self.health().await;
        assert_eq!(state["relink_required"], false);
        assert!(state.get("startup_waiting_reason").is_none());
    }

    async fn relink(&self) {
        self.until("auth.relink_required", 1).await;
        let state = self.health().await;
        assert_eq!(state["relink_required"], true);
        assert!(state.get("startup_waiting_reason").is_none());
        assert!(self.observer.commands().is_empty());
        let rows = self.until("screen.listening", 1).await;
        let address: SocketAddr = rows[0]["address"].as_str().unwrap().parse().unwrap();
        assert!(address.ip().is_loopback());
        let mut screen = TcpStream::connect(address).await.unwrap();
        screen
            .write_all(b"GET /events?token=synthetic-screen-pair HTTP/1.1\r\nHost: local\r\n\r\n")
            .await
            .unwrap();
        let mut lines = BufReader::new(screen).lines();
        assert_eq!(lines.next_line().await.unwrap().unwrap(), "HTTP/1.1 200 OK");
        loop {
            let line = lines.next_line().await.unwrap().unwrap();
            if let Some(data) = line.strip_prefix("data: ") {
                let frame: Value = serde_json::from_str(data).unwrap();
                assert_eq!(
                    frame["state"],
                    json!({"state":"error","relink":true,
                    "message":"Run echo-bridge signin with your config, then restart the bridge."})
                );
                break;
            }
        }
    }
}

fn count(rows: &[Value], event: &str) -> usize {
    rows.iter().filter(|row| row["event"] == event).count()
}

fn config(root: &Path, home: &Path) -> BridgeConfig {
    let path = root.join("bridge.toml");
    let example = include_str!("../../../../../examples/bridge.example.toml");
    std::fs::write(&path, example).unwrap();
    let mut config = BridgeConfig::load(path).unwrap();
    config.codex.home = Some(home.to_path_buf());
    config.mcp.server.clear();
    config.audit.log_dir = root.join("audit");
    config.screen.listen = (Ipv4Addr::LOCALHOST, 0).into();
    config.screen.pairing_token_file = root.join("screen-token");
    std::fs::write(&config.screen.pairing_token_file, "synthetic-screen-pair\n").unwrap();
    config
}

async fn exercise(reply: Reply, generations: usize, inspect: impl AsyncFnOnce(&Fixture)) -> Vec<Value> {
    let _clock = Clock::hold();
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().join("codex-home");
    let mut owner = SupervisorConfig::new(PathBuf::new(), home.clone());
    owner.home_mode = HomeMode::Chatgpt;
    let lease = LocalHome::reserve(&owner).unwrap();
    std::fs::write(lease.path().join("auth.json"), AUTH).unwrap();
    drop(lease);
    let fixture = Fixture {
        trace: directory.path().join("trace"),
        observer: Observer::default(),
        backend: Backend::new(reply),
    };
    let prepared = Configured::new(
        config(directory.path(), &home),
        fixture.trace.clone(),
        (Ipv4Addr::LOCALHOST, 0).into(),
    )
    .unwrap();
    let (stop, stopping) = oneshot::channel();
    let work = fixture.backend.scope(prepared.execute(
        FakeConnector::new(fixture.observer.clone()),
        async || -> Result<echo_media::Peer, Error> { unreachable!("no wake, no media") },
        vec![],
        async {
            stopping.await.unwrap();
        },
    ));
    let observe = async {
        inspect(&fixture).await;
        stop.send(()).unwrap();
    };
    let (result, ()) = Box::pin(async { tokio::join!(work, observe) }).await;
    let rows = fixture.rows();
    let expected = if count(&rows, "auth.relink_required") == 1 {
        Err(Error::Authorization)
    } else {
        Ok(())
    };
    assert_eq!(result, expected);
    assert_eq!(fixture.backend.started.load(Ordering::SeqCst), generations);
    assert_eq!(fixture.backend.joined.load(Ordering::SeqCst), generations);
    let commands = fixture.observer.commands();
    if count(&rows, "bridge.ready") == 1 {
        assert_eq!(commands, CONNECTED);
    } else {
        assert!(commands.is_empty());
    }
    let lease = LocalHome::reserve(&owner).unwrap();
    assert_eq!(std::fs::read(lease.path().join("auth.json")).unwrap(), AUTH);
    assert_presentation_released(&rows);
    rows
}

fn assert_presentation_released(rows: &[Value]) {
    let receipts: Vec<_> = rows
        .iter()
        .filter(|row| matches!(row["event"].as_str(), Some("health.released" | "screen.released")))
        .collect();
    let events: Vec<_> = receipts.iter().map(|row| row["event"].as_str().unwrap()).collect();
    assert_eq!(events, ["health.released", "screen.released"]);
    for row in receipts {
        let screen = row["event"] == "screen.released";
        assert_eq!(row.as_object().unwrap().len(), if screen { 4 } else { 3 });
        if screen {
            assert_eq!(row["dropped_clients"], 0);
        }
        assert_eq!(row["provider_auth_mode"], "chatgpt");
        assert!(row["elapsed_ms"].is_u64());
    }
}

#[tokio::test(start_paused = true)]
async fn t3_configured_startup_two_refusals_then_ready_without_relink_or_restart() {
    let socket = TcpSocket::new_v4().unwrap();
    socket.bind((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
    let rows = exercise(Reply::Probe(socket.local_addr().unwrap()), 3, async |fixture| {
        fixture.waiting(1).await;
        tokio::time::advance(Duration::from_millis(1001)).await;
        fixture.waiting(2).await;
        let provider = socket.listen(1).unwrap();
        tokio::time::advance(Duration::from_millis(2001)).await;
        let _accepted = provider.accept().await.unwrap();
        fixture.ready().await;
        assert_eq!(
            *fixture.backend.probes.lock().unwrap(),
            [
                Err(ErrorKind::ConnectionRefused),
                Err(ErrorKind::ConnectionRefused),
                Ok(())
            ]
        );
    })
    .await;
    assert_eq!(count(&rows, "bridge.recovering"), 2);
    assert_eq!(count(&rows, "auth.relink_required"), 0);
    assert_eq!(count(&rows, "bridge.ready"), 1);
}

#[tokio::test(start_paused = true)]
async fn t3_configured_startup_timeout_retries_and_auth_transition_clears_waiting() {
    for reject in [false, true] {
        let rows = exercise(Reply::DiscoveryTimeout, 2, async |fixture| {
            fixture.waiting(1).await;
            *fixture.backend.reply.lock().unwrap() = if reject {
                Reply::DiscoveryUnauthorized
            } else {
                Reply::Chatgpt
            };
            tokio::time::advance(Duration::from_millis(1001)).await;
            if reject {
                fixture.relink().await;
            } else {
                fixture.ready().await;
            }
        })
        .await;
        assert_eq!(count(&rows, "bridge.recovering"), 1);
        assert_eq!(count(&rows, "bridge.ready"), usize::from(!reject));
        assert_eq!(count(&rows, "auth.relink_required"), usize::from(reject));
    }
}

#[tokio::test(start_paused = true)]
async fn t3_configured_startup_definite_auth_keeps_existing_admission() {
    for (reply, happy) in [
        (Reply::Chatgpt, true),
        (Reply::DiscoveryUnauthorized, false),
        (Reply::Rejected("invalid_token"), false),
        (Reply::Rejected("invalid_grant"), false),
        (Reply::SignedOut, false),
        (Reply::ApiKey, false),
    ] {
        let rows = exercise(reply, 1, async |fixture| {
            if happy {
                fixture.ready().await;
            } else {
                fixture.relink().await;
            }
        })
        .await;
        assert_eq!(count(&rows, "bridge.ready"), usize::from(happy));
        assert_eq!(count(&rows, "auth.relink_required"), usize::from(!happy));
        assert_eq!(count(&rows, "bridge.recovering"), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn t3_configured_startup_cancel_during_account_or_retry_releases_all_owners() {
    for blocked in [false, true] {
        let reply = if blocked { Reply::Held } else { Reply::DiscoveryTimeout };
        let rows = exercise(reply, 1, async |fixture| {
            if blocked {
                fixture.backend.account_read.notified().await;
                assert_eq!(fixture.backend.joined.load(Ordering::SeqCst), 0);
            } else {
                fixture.waiting(1).await;
            }
        })
        .await;
        assert_eq!(count(&rows, "bridge.ready"), 0);
        assert_eq!(count(&rows, "bridge.recovering"), usize::from(!blocked));
    }
}

#[tokio::test(start_paused = true)]
async fn t3_configured_startup_stalled_account_deadline_retries_to_ready() {
    let rows = exercise(Reply::Held, 2, async |fixture| {
        fixture.backend.account_read.notified().await;
        assert!(fixture.observer.commands().is_empty());
        tokio::time::advance(Duration::from_millis(30001)).await;
        fixture.waiting(1).await;
        *fixture.backend.reply.lock().unwrap() = Reply::Chatgpt;
        tokio::time::advance(Duration::from_millis(1001)).await;
        fixture.ready().await;
    })
    .await;
    assert_eq!(count(&rows, "bridge.recovering"), 1);
    assert_eq!(count(&rows, "bridge.ready"), 1);
}
