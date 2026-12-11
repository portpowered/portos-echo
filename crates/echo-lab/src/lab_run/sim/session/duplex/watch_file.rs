//! Drive a runner watch and a real exec-role file write in one voice run.
use super::{duplex::World, in_session, oracle, provider::Control, wake};
use crate::lab_run::{
    Driver, Step,
    run_options::Options,
    run_report::Artifacts,
    sim::{m2::codex::config::Root, process, selectors, trace::Trace},
};
use serde_json::{Value, json};
use std::{
    fs::{self, DirBuilder},
    net::{SocketAddr, TcpListener},
    os::unix::fs::DirBuilderExt as _,
    path::Path,
};
use tokio::process::{Child, Command};

pub const ID: &str = "wake-watch-file";
const LABEL: &str = "Build marker";
const PROMPT: &str = "The synthetic marker is ready.";
const OPENING: &str = "The watch is armed.";
const PATH: &str = "ready.txt";
const MARKER: &str = "written through exec";

pub struct FileWatch<'a> {
    options: &'a Options,
    runtime: tokio::runtime::Runtime,
    trace: Option<Trace>,
}

impl<'a> FileWatch<'a> {
    pub fn new(options: &'a Options) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|_| "file watch: runtime unavailable")?;
        Ok(Self {
            options,
            runtime,
            trace: None,
        })
    }
}

impl Driver for FileWatch<'_> {
    fn execute(&mut self, step: &Step, _: usize, _: Option<&Step>, artifacts: &mut Artifacts) -> Result<(), String> {
        match step {
            Step::Press(key) if key == "wake" && self.trace.is_none() => {
                self.trace = Some(self.runtime.block_on(journey(self.options, artifacts))?);
                Ok(())
            }
            Step::Trace(values) => {
                let trace = self.trace.as_ref().ok_or("file watch: missing completed run")?;
                selectors::check(&trace.records, &selectors::parse(values)?, Some("run-1"))
            }
            _ => Err("file watch: expected wake followed by trace checks".into()),
        }
    }

    fn close(&mut self, _: &mut Artifacts) -> Result<(), String> {
        Ok(())
    }
}

fn script() -> Value {
    json!({"realtime_loop":true,"turns":[[
        {"call":"watch","model":"gpt-6.1-sol","arguments":{
            "label":LABEL,"prompt":PROMPT,"on":{"source":"file","path":PATH,"change":"created"},
            "params":{"job":"synthetic"},"timeout_seconds":30,"speak":false
        }},
        {"call":"exec_command","arguments":{"cmd":format!("printf '%s' '{MARKER}' > {PATH}"),"yield_time_ms":5000}},
        {"say":OPENING}
    ]]})
}

async fn journey(options: &Options, artifacts: &mut Artifacts) -> Result<Trace, String> {
    let home = Root::create(artifacts.root.join("watch.home"))?;
    let home_path = home
        .0
        .canonicalize()
        .map_err(|_| "file watch: cannot resolve fixture home")?;
    let (mut exec, listen) = start_exec(options, &home_path).await?;
    let mut world = World::start_configured(
        options,
        artifacts.root.join("watch.private"),
        &script(),
        |root| configure(root, &home_path, listen),
        false,
        Some(1_796_626_200),
    )
    .await?;
    let result = tokio::time::timeout(wake::PHASE_CEILING, run_watch(&mut world)).await;
    if !matches!(&result, Ok(Ok(()))) {
        wake::retain_trace(&mut world, artifacts)?;
    }
    let observed = world.provider.observed.clone();
    let closed = world.close().await;
    exec.kill().await.map_err(|_| "file watch: cannot reap exec role")?;
    result.map_err(|_| "file watch: turn sequence timed out")??;
    let (snapshot, trace) = closed?;
    wake::save_trace(&trace, &artifacts.root)?;
    artifacts.evidence.push("wake.trace.jsonl".into());
    verify(&observed.borrow(), &snapshot, &trace, &home_path, artifacts)?;
    Ok(trace)
}

async fn start_exec(options: &Options, home: &Path) -> Result<(Child, SocketAddr), String> {
    let workspace = home.join("workspace");
    DirBuilder::new()
        .mode(0o700)
        .create(&workspace)
        .map_err(|_| "file watch: cannot create workspace")?;
    let token_file = home.join("exec-token.txt");
    fs::write(&token_file, "be".repeat(32)).map_err(|_| "file watch: cannot write synthetic token")?;
    let hash = Command::new("sha256sum")
        .arg(&token_file)
        .output()
        .await
        .map_err(|_| "file watch: cannot hash token")?;
    let digest = std::str::from_utf8(&hash.stdout)
        .ok()
        .and_then(|line| line.split_whitespace().next())
        .filter(|_| hash.status.success())
        .ok_or("file watch: token digest unavailable")?;
    let listen = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .and_then(|listener| listener.local_addr())
        .map_err(|_| "file watch: cannot allocate exec address")?;
    let bridge = options
        .bridge
        .as_deref()
        .ok_or("file watch: missing bridge executable")?;
    let exec = Command::new(bridge)
        .args([
            "exec",
            "--listen",
            &listen.to_string(),
            "--token-sha256",
            digest,
            "--workspace",
        ])
        .arg(workspace)
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "file watch: cannot launch exec role")?;
    process::admit(&mut Vec::new(), listen, process::readiness_deadline(), process::connect).await?;
    Ok((exec, listen))
}

fn configure(root: &Path, home: &Path, listen: SocketAddr) -> Result<(), String> {
    let path = root.join("configured.private/bridge.toml");
    let text = fs::read_to_string(&path).map_err(|_| "file watch: missing fixture config")?;
    let text = text
        .replace("[live]\n", "[live]\nprotocol = \"realtime\"\n")
        .replace("delegate_model = 'gpt-5.4'", "delegate_model = 'gpt-6.1-sol'");
    fs::write(path, format!("{text}\n[codex.exec]\nlisten = '{listen}'\ntoken_file = '{}'\nworkspace = '{}'\n\n[home]\ndir = '{}'\nagent_tools = false\n",
        home.join("exec-token.txt").display(), home.join("workspace").display(), home.display(),
    )).map_err(|_| "file watch: cannot configure the exec role".into())
}

async fn run_watch(world: &mut World) -> Result<(), String> {
    world.satellite.wake().await?;
    world.connected().await?;
    world.provider.control(Control::Delegate(0)).await?;
    world
        .wait(
            "watch and exec receipts",
            |world| world.provider.count("models") == 3,
            0,
        )
        .await?;
    let receipt = oracle::decode(&world.provider.observed.borrow()["models"][1]["outputs"][0]);
    if receipt != Some(json!({"id":"w_1","label":LABEL,"state":"armed"})) {
        return Err("file watch: wrong arm receipt".into());
    }
    world
        .wait("runner handback", |world| world.count("delegation.resolved") == 1, 20)
        .await?;
    in_session::play_realtime(world, 0, OPENING).await?;
    world
        .wait("watch item", |world| world.provider.count("realtime_inputs") == 1, 100)
        .await?;
    let next_poll = world.epoch() + 1000;
    world
        .wait("one more file poll boundary", |world| world.epoch() >= next_poll, 100)
        .await
}

fn verify(
    observed: &Value,
    snapshot: &Value,
    trace: &Trace,
    home: &Path,
    artifacts: &mut Artifacts,
) -> Result<(), String> {
    let items = observed["realtime_inputs"]
        .as_array()
        .ok_or("file watch: missing items")?;
    let [item] = items.as_slice() else {
        return Err("file watch: expected exactly one item".into());
    };
    let (text, params) = item
        .as_str()
        .and_then(|item| item.split_once("\n```json\n"))
        .ok_or("file watch: missing private facts")?;
    let facts = params
        .strip_suffix("\n```")
        .and_then(|json| serde_json::from_str::<Value>(json).ok());
    let expected = json!({"job":"synthetic","fired":{"path":PATH,"change":"created"}});
    if facts.as_ref() != Some(&expected)
        || !text.starts_with("[Wake w_1 · watch \"Build marker\" · fired ")
        || !text.lines().any(|line| line == PROMPT)
        || observed["realtime_responses"] != json!([])
        || snapshot["calls"] != 1
        || snapshot["external"] != 0
        || fs::read_to_string(home.join("workspace").join(PATH)).ok().as_deref() != Some(MARKER)
    {
        return Err("file watch: wrong marker, run, wake content or speech request".into());
    }
    let armed = trace.records.iter().filter(|row| row["event"] == "watch.armed").count();
    let fired = trace.records.iter().filter(|row| row["event"] == "watch.fired").count();
    let delivered = trace
        .records
        .iter()
        .filter(|row| row["event"] == "wake.delivered")
        .count();
    if (armed, fired, delivered) != (1, 1, 1) {
        return Err(format!(
            "file watch: expected 1/1/1 armed, fired and delivered; got {armed}/{fired}/{delivered}"
        ));
    }
    let evidence = json!({"run_id":"run-1","armed":armed,"fired":fired,"delivered":delivered,
        "items":items.len(),"speech_requests":0,"params":expected,"marker":MARKER});
    artifacts.event("sim.file_watch", None, Some(&evidence.to_string()))?;
    artifacts.checks.insert("file_watch".into(), true);
    Ok(())
}
