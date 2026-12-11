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
pub const PARK_ID: &str = "wake-parked-file";
const LABEL: &str = "Build marker";
const PROMPT: &str = "The synthetic marker is ready.";
const OPENING: &str = "The watch is armed.";
const PATH: &str = "ready.txt";
const MARKER: &str = "written through exec";

pub struct FileWatch<'a> {
    options: &'a Options,
    runtime: tokio::runtime::Runtime,
    trace: Option<Trace>,
    parked: bool,
}

impl<'a> FileWatch<'a> {
    pub fn new(options: &'a Options, id: &str) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|_| "file watch: runtime unavailable")?;
        Ok(Self {
            options,
            runtime,
            trace: None,
            parked: id == PARK_ID,
        })
    }
}

impl Driver for FileWatch<'_> {
    fn execute(
        &mut self,
        step: &Step,
        index: usize,
        _: Option<&Step>,
        artifacts: &mut Artifacts,
    ) -> Result<(), String> {
        match step {
            Step::Press(key) if key == "wake" && self.trace.is_none() => {
                self.trace = Some(self.runtime.block_on(journey(self.options, artifacts, self.parked))?);
                Ok(())
            }
            Step::Trace(values) => {
                let trace = self.trace.as_ref().ok_or("file watch: missing completed run")?;
                let run = if self.parked && index == 2 { "run-2" } else { "run-1" };
                selectors::check(&trace.records, &selectors::parse(values)?, Some(run))
            }
            _ => Err("file watch: expected wake followed by trace checks".into()),
        }
    }

    fn close(&mut self, _: &mut Artifacts) -> Result<(), String> {
        Ok(())
    }
}

fn script(parked: bool) -> Value {
    let mut turns = vec![json!({"call":"watch","model":"gpt-6.1-sol","arguments":{
        "label":LABEL,"prompt":PROMPT,"on":{"source":"file","path":PATH,"change":"created"},
        "params":{"job":"synthetic"},"timeout_seconds":30,"speak":parked
    }})];
    if !parked {
        turns.push(json!({"call":"exec_command","arguments":{"cmd":format!("printf '%s' '{MARKER}' > {PATH}"),"yield_time_ms":5000}}));
    }
    turns.push(json!({"say":OPENING}));
    json!({"realtime_loop":true,"turns":[turns]})
}

async fn journey(options: &Options, artifacts: &mut Artifacts, parked: bool) -> Result<Trace, String> {
    let home = Root::create(artifacts.root.join("watch.home"))?;
    let home_path = home
        .0
        .canonicalize()
        .map_err(|_| "file watch: cannot resolve fixture home")?;
    let (mut exec, listen) = start_exec(options, &home_path).await?;
    let mut world = World::start_configured(
        options,
        artifacts.root.join("watch.private"),
        &script(parked),
        |root| configure(root, &home_path, listen),
        parked,
        Some(1_796_626_200),
    )
    .await?;
    let result = tokio::time::timeout(wake::PHASE_CEILING, run_watch(&mut world, &home_path, parked)).await;
    if parked || !matches!(&result, Ok(Ok(()))) {
        wake::retain_trace(&mut world, artifacts)?;
    }
    let observed = world.provider.observed.clone();
    let closed = world.close().await;
    exec.kill().await.map_err(|_| "file watch: cannot reap exec role")?;
    result.map_err(|_| "file watch: turn sequence timed out")??;
    let (snapshot, trace) = closed?;
    wake::save_trace(&trace, &artifacts.root)?;
    if !parked {
        artifacts.evidence.push("wake.trace.jsonl".into());
    }
    if parked {
        verify_park(&observed.borrow(), &snapshot, &trace, artifacts)?;
    } else {
        verify(&observed.borrow(), &snapshot, &trace, &home_path, artifacts)?;
    }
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
        .replace("[trace]\npayloads = true\n", "[trace]\npayloads = false\n")
        .replace("[live]\n", "[live]\nprotocol = \"realtime\"\n")
        .replace("delegate_model = 'gpt-5.4'", "delegate_model = 'gpt-6.1-sol'");
    if !text.contains("[trace]\npayloads = false\n") {
        return Err("file watch: missing fixture trace payload opt-out".into());
    }
    fs::write(path, format!("{text}\n[codex.exec]\nlisten = '{listen}'\ntoken_file = '{}'\nworkspace = '{}'\n\n[home]\ndir = '{}'\nagent_tools = false\n",
        home.join("exec-token.txt").display(), home.join("workspace").display(), home.display(),
    )).map_err(|_| "file watch: cannot configure the exec role".into())
}

async fn run_watch(world: &mut World, home: &Path, parked: bool) -> Result<(), String> {
    world.satellite.wake().await?;
    world.connected().await?;
    world.provider.control(Control::Delegate(0)).await?;
    world
        .wait(
            "watch and exec receipts",
            |world| world.provider.count("models") == if parked { 2 } else { 3 },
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
    if parked {
        return park_and_write(world, home).await;
    }
    world
        .wait("watch item", |world| world.provider.count("realtime_inputs") == 1, 100)
        .await?;
    let next_poll = world.epoch() + 1000;
    world
        .wait("one more file poll boundary", |world| world.epoch() >= next_poll, 100)
        .await
}

async fn park_and_write(world: &mut World, home: &Path) -> Result<(), String> {
    world
        .wait("closed and parked", |world| world.count("session.parked") == 1, 100)
        .await?;
    if world.count("session.ended") != 0 || world.count("wake.delivered") != 0 {
        return Err("file park: ended or fired before the marker was written".into());
    }
    fs::write(home.join("workspace").join(PATH), MARKER).map_err(|_| "file park: cannot write marker")?;
    world.run_id = "run-2";
    world
        .wait(
            "resumed watch delivery",
            |world| {
                world.count("wake.delivered") == 1
                    && world.provider.count("realtime_inputs") == 1
                    && world.provider.count("realtime_responses") == 1
            },
            100,
        )
        .await?;
    let ready_before_reply = ready_count(world);
    in_session::play_realtime(world, 1, "The marker was observed.").await?;
    world
        .wait(
            "resumed run completed",
            |world| world.count("session.ended") == 1 && ready_count(world) == ready_before_reply + 1,
            20,
        )
        .await
}

fn ready_count(world: &World) -> usize {
    world
        .trace
        .records
        .iter()
        .filter(|row| row["event"] == "bridge.ready")
        .count()
}

fn verify_park(observed: &Value, snapshot: &Value, trace: &Trace, artifacts: &mut Artifacts) -> Result<(), String> {
    verify_park_call_order(trace)?;
    let rows: Vec<_> = trace
        .records
        .iter()
        .filter(|row| {
            matches!(
                row["event"].as_str(),
                Some("watch.armed" | "watch.fired" | "session.parked" | "session.unparked" | "wake.delivered")
            )
        })
        .collect();
    let [armed, park, fired, resume, delivered] = rows.as_slice() else {
        return Err("file park: expected one arm, park, fire, resume and delivery".into());
    };
    let id = park["session_id"]
        .as_str()
        .ok_or("file park: missing logical session")?;
    if armed["event"] != "watch.armed"
        || park["event"] != "session.parked"
        || park["watches"] != 1
        || fired["event"] != "watch.fired"
        || resume["event"] != "session.unparked"
        || resume["by"] != "wake"
        || delivered["event"] != "wake.delivered"
        || delivered["origin"] != "watch"
        || delivered["via"] != "start"
        || park["run_id"] != "run-1"
        || resume["run_id"] != "run-2"
        || delivered["run_id"] != "run-2"
        || resume["session_id"] != id
        || delivered["session_id"] != id
        || snapshot["calls"] != 2
        || snapshot["external"] != 0
    {
        return Err("file park: wrong order, counts, or session identity".into());
    }
    let expected = json!({"job":"synthetic","fired":{"path":PATH,"change":"created"}});
    let item = observed["realtime_inputs"]
        .as_array()
        .filter(|items| items.len() == 1)
        .and_then(|items| items[0].as_str())
        .ok_or("file park: expected one startup item")?;
    let (text, params) = item
        .split_once("\n```json\n")
        .ok_or("file park: missing private facts")?;
    let facts = params
        .strip_suffix("\n```")
        .and_then(|body| serde_json::from_str::<Value>(body).ok());
    if facts.as_ref() != Some(&expected)
        || !text.starts_with("[Wake w_1 · watch \"Build marker\" · fired ")
        || !text.lines().any(|line| line == PROMPT)
        || observed["realtime_responses"].as_array().map(Vec::len) != Some(1)
    {
        return Err("file park: wrong startup text, private parameters or speech intent".into());
    }
    let evidence = json!({"calls":snapshot["calls"],"parked":1,"watches":1,"unparked_by":"wake","delivered_via":"start",
        "same_session":true,"park_run":park["run_id"],"resume_run":resume["run_id"],"exact_provider_params":true});
    artifacts.event("sim.parked_file_watch", None, Some(&evidence.to_string()))?;
    artifacts.checks.insert("parked_file_watch".into(), true);
    Ok(())
}

fn verify_park_call_order(trace: &Trace) -> Result<(), String> {
    let edges: Vec<_> = trace
        .records
        .iter()
        .filter_map(|row| row["event"].as_str())
        .filter(|event| matches!(*event, "call.realtime_start_sent" | "session.parked"))
        .collect();
    if edges == ["call.realtime_start_sent", "session.parked", "call.realtime_start_sent"] {
        Ok(())
    } else {
        Err(format!("file park: wrong call order {edges:?}"))
    }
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
        "items":items.len(),"speech_requests":0,"exact_provider_params":true,"marker_matched":true});
    artifacts.event("sim.file_watch", None, Some(&evidence.to_string()))?;
    artifacts.checks.insert("file_watch".into(), true);
    Ok(())
}
