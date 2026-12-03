//! T3 configured call recovery with typed Codex, loopback MCP, and fake media/device.
use super::Clock;
use crate::{bridge_operator::codex_host::TEST_LAUNCHER, bridge_voice::Configured};
use echo_codex::codex_supervisor::{HomeMode, LocalHome, Supervisor, SupervisorConfig};
use echo_config::{BridgeConfig, McpAuth};
use echo_core_api::{Clock as _, SystemClock};
use echo_link::{
    RunFailure,
    fake::{Command, FakeConnector, Observer},
};
use echo_media::PeerState;
use serde_json::{Value, json};
use std::{
    io::ErrorKind,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, atomic::Ordering},
    time::Duration,
};
use tokio::sync::{Notify, oneshot, watch};

#[path = "../../../tests/codex_operator/tools/media_peer.rs"]
mod media_peer;
#[path = "recovery_peer.rs"]
mod recovery_peer;
use media_peer::Media;
use recovery_peer::{Launcher, Peer, Reply};

const FOLLOWUP_SECONDS: u32 = 3;

struct Fixture {
    trace: PathBuf,
    observer: Observer,
    peer: Arc<Peer>,
    lost: Arc<Notify>,
}

impl Fixture {
    fn rows(&self) -> Vec<Value> {
        let trace = match std::fs::read_to_string(&self.trace) {
            Ok(trace) => trace,
            Err(error) if error.kind() == ErrorKind::NotFound => return Vec::new(),
            Err(error) => panic!("read call recovery trace: {error}"),
        };
        trace.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
    }

    async fn traced(&self, event: &str, count: usize) {
        let ceiling = SystemClock.now().monotonic + Duration::from_secs(7);
        while self.count(event) < count {
            assert!(
                SystemClock.now().monotonic < ceiling,
                "waiting for {event} #{count}: {:?}",
                self.rows()
            );
            tokio::task::yield_now().await;
        }
    }

    fn count(&self, event: &str) -> usize {
        self.rows().iter().filter(|row| row["event"] == event).count()
    }

    fn sent(&self, command: &Command) -> usize {
        self.observer.commands().iter().filter(|sent| *sent == command).count()
    }

    fn cuts(&self) -> usize {
        self.observer
            .commands()
            .iter()
            .filter(|sent| matches!(sent, Command::Cut(_)))
            .count()
    }

    async fn cut(&self, count: usize) {
        until("playback cut", || self.cuts() >= count).await;
        self.observer.finish(Ok(()));
    }

    async fn answered(&self, count: usize) {
        until("tool reply", || self.peer.results.lock().unwrap().len() >= count).await;
        let results = self.peer.results.lock().unwrap();
        assert_eq!(results.len(), count);
        assert_eq!(
            results[count - 1],
            json!({"contentItems":[{"type":"inputText", "text":"[{\"text\":\"delegated echo\",\"type\":\"text\"}]"}], "success":true})
        );
    }

    async fn recover(&self) {
        self.traced("bridge.recovering", 1).await;
        assert_eq!(self.peer.started.load(Ordering::SeqCst), 1);
        assert_eq!(self.peer.joined.load(Ordering::SeqCst), 1);
        tokio::time::advance(Duration::from_millis(1001)).await;
        self.traced("bridge.ready", 2).await;
    }

    fn stayed_up(&self) {
        assert_eq!(self.count("bridge.error"), 0);
        assert_eq!(self.count("bridge.recovering"), 1);
        assert_eq!(self.count("bridge.ready"), 2);
        assert_eq!(self.peer.started.load(Ordering::SeqCst), 2);
        assert_eq!(self.peer.joined.load(Ordering::SeqCst), 2);
        assert_eq!(self.sent(&Command::Connect), 1);
        assert_eq!(self.sent(&Command::Capture), 1);
        assert_eq!(self.sent(&Command::Close), 1);
        assert_eq!(self.observer.commands().last(), Some(&Command::Close));
    }
}

async fn until(phase: &str, observed: impl Fn() -> bool) {
    let ceiling = SystemClock.now().monotonic + Duration::from_secs(7);
    while !observed() {
        assert!(SystemClock.now().monotonic < ceiling, "waiting for {phase}");
        tokio::task::yield_now().await;
    }
}

fn config(root: &Path, home: &Path, url: &str) -> BridgeConfig {
    let path = root.join("bridge.toml");
    std::fs::write(&path, include_str!("../../../../../examples/bridge.example.toml")).unwrap();
    let mut config = BridgeConfig::load(path).unwrap();
    config.codex.home = Some(home.to_path_buf());
    config.audit.log_dir = root.join("audit");
    config.screen.listen = (Ipv4Addr::LOCALHOST, 0).into();
    config.screen.pairing_token_file = root.join("screen-token");
    std::fs::write(&config.screen.pairing_token_file, "synthetic-screen-pair\n").unwrap();
    config.wake_earcon = false;
    config.voice.session_listen_seconds = FOLLOWUP_SECONDS;
    let server = &mut config.mcp.server[0];
    server.url = url.into();
    server.auth = McpAuth::None;
    server.bearer_file = None;
    server.allow_tools = ["test.echo", "test.wait", "test.requires_approval", "ui.show_emotion"]
        .map(String::from)
        .to_vec();
    config
}

async fn journey(reply: Reply, inspect: impl AsyncFnOnce(&Fixture)) {
    let _clock = Clock::hold();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let spoof = echo_spoof_mcp::Spoof::start(echo_spoof_mcp::Options::default())
        .await
        .unwrap();
    let mut home = SupervisorConfig::new(PathBuf::new(), root.join("codex-home"));
    home.home_mode = HomeMode::Chatgpt;
    let fixture = Fixture {
        trace: root.join("recovery-trace"),
        observer: Observer::default(),
        peer: Peer::new(reply),
        lost: Arc::default(),
    };
    let prepared = Configured::new(
        config(root, &home.codex_home, spoof.url()),
        fixture.trace.clone(),
        (Ipv4Addr::LOCALHOST, 0).into(),
    )
    .unwrap();
    let result = drive(prepared, &fixture, inspect).await;
    assert_eq!(result, Ok(()));
    fixture.stayed_up();
    assert_eq!(
        spoof.snapshot().unwrap().calls.len(),
        fixture.peer.results.lock().unwrap().len()
    );
    drop(LocalHome::reserve(&home).unwrap());
    spoof.shutdown().await.unwrap();
}

async fn drive(
    prepared: Configured,
    fixture: &Fixture,
    inspect: impl AsyncFnOnce(&Fixture),
) -> Result<(), crate::Error> {
    let (stop, stopping) = oneshot::channel();
    let peer = fixture.peer.clone();
    let work = TEST_LAUNCHER.scope(
        Box::new(move |config| Supervisor::new_local(config, Launcher(peer.clone()))),
        prepared.execute(
            FakeConnector::new(fixture.observer.clone()),
            async || {
                Ok(Media {
                    state: watch::channel(PeerState::New).0,
                    closed: Arc::default(),
                    setup: OnceLock::new(),
                    lost: fixture.lost.clone(),
                })
            },
            vec![],
            async { stopping.await.unwrap() },
        ),
    );
    tokio::pin!(work);
    tokio::select! {
        result = &mut work => panic!("the bridge ended by itself: {result:?}"),
        () = async {
            fixture.traced("bridge.ready", 1).await;
            inspect(fixture).await;
        } => (),
    }
    let before = fixture.cuts();
    stop.send(()).unwrap();
    let receipts = async {
        fixture.cut(before + 1).await;
        std::future::pending::<()>().await;
    };
    tokio::select! {
        result = &mut work => result,
        () = receipts => unreachable!(),
    }
}

#[tokio::test(start_paused = true)]
async fn t3_configured_recovery_active_media_failure_ends_only_that_run() {
    journey(Reply::Tool, async |fixture| {
        fixture.observer.wake("first", vec![]);
        fixture.answered(1).await;
        fixture.lost.notify_one();
        fixture.cut(1).await;
        fixture.recover().await;
        assert_eq!(fixture.peer.calls.load(Ordering::SeqCst), 1);
        fixture.observer.wake("second", vec![]);
        fixture.answered(2).await;
        assert_eq!(fixture.count("run.started"), 2);
        assert_eq!(fixture.sent(&Command::FailRun(RunFailure::Unavailable)), 1);
        let rows = fixture.rows();
        let retry = rows.iter().find(|row| row["event"] == "bridge.recovering").unwrap();
        assert_eq!(
            (&retry["run_id"], &retry["attempt"], &retry["delay_ms"]),
            (&json!("run-1"), &json!(1), &json!(1000))
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn t3_configured_recovery_idle_media_failure_keeps_the_device() {
    journey(Reply::Transcript, async |fixture| {
        for run in 1..=2 {
            fixture.observer.wake("reply", vec![]);
            until("reply stop", || fixture.sent(&Command::Stop) >= run).await;
            fixture.observer.finish(Ok(()));
            fixture.traced("reply.played", run).await;
            tokio::time::advance(Duration::from_secs(u64::from(FOLLOWUP_SECONDS)) + Duration::from_millis(1)).await;
            fixture.traced("bridge.run_completed", run).await;
            if run == 1 {
                fixture.lost.notify_one();
                fixture.recover().await;
            }
        }
        assert_eq!(fixture.count("run.started"), 2);
        assert_eq!(fixture.sent(&Command::FailRun(RunFailure::Unavailable)), 0);
        let rows = fixture.rows();
        let close = rows.iter().find(|row| row["event"] == "live.closed").unwrap();
        assert_eq!(close["reason"], "failed");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn t3_configured_recovery_disconnected_generation_retires_before_readmission() {
    journey(Reply::Tool, async |fixture| {
        fixture.peer.disconnected.notify_one();
        fixture.recover().await;
        assert_eq!(fixture.peer.calls.load(Ordering::SeqCst), 0);
        fixture.observer.wake("after readmission", vec![]);
        fixture.answered(1).await;
        assert_eq!(fixture.count("run.started"), 1);
        assert_eq!(fixture.sent(&Command::FailRun(RunFailure::Unavailable)), 0);
    })
    .await;
}
