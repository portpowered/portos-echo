//! The start/end journey crosses the delivered bridge's gateway and device boundaries.
use super::{controlled, m2::codex::config::Root, m3, process::Process, production, selectors, trace::Trace};
use crate::lab_run::{Driver, EndpointAction, Step, run_options::Options, run_report::Artifacts};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{process::Command, time::Instant};

pub(in crate::lab_run) const ID: &str = echo_lab_core::scenario_ids::ADMISSION;
const DEVICE: &str = "10000000-0000-4000-8000-000000000001";
const NAME: &str = "Synthetic admission";
pub(super) const EPOCH: u64 = 1_800_000_000;

pub(in crate::lab_run) struct Admission<'a> {
    options: &'a Options,
    runtime: tokio::runtime::Runtime,
    world: World,
}

#[derive(Default)]
struct World {
    private: Option<Root>,
    peer: Option<Process>,
    live: Option<m3::live::Live>,
    bridge: Option<Process>,
    session: Option<String>,
    root: PathBuf,
    ended: bool,
}

impl<'a> Admission<'a> {
    pub fn new(options: &'a Options) -> Result<Self, String> {
        if options.scenarios.len() != 1 {
            return Err("admission: expected one T3 scenario".into());
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "admission: cannot create runtime")?;
        Ok(Self {
            options,
            runtime,
            world: World::default(),
        })
    }
}

impl Driver for Admission<'_> {
    fn execute(&mut self, step: &Step, _: usize, _: Option<&Step>, artifacts: &mut Artifacts) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(45);
        self.runtime.block_on(controlled(
            async {
                match step {
                    Step::Endpoint(EndpointAction::Start) if self.world.bridge.is_none() => {
                        self.world.launch(self.options).await?;
                        self.world.start().await
                    }
                    Step::Endpoint(EndpointAction::End) if !self.world.ended => self.world.end(artifacts).await,
                    Step::Trace(values) if self.world.ended => {
                        selectors::check(&self.world.trace(false)?.records, &selectors::parse(values)?, None)
                    }
                    _ => Err("admission: expected start-session, end-session, then lifecycle expectations".into()),
                }
            },
            self.options.cancel.as_deref(),
            deadline,
        ))
    }

    fn close(&mut self, artifacts: &mut Artifacts) -> Result<(), String> {
        self.runtime.block_on(self.world.close(artifacts))
    }
}

impl World {
    async fn launch(&mut self, options: &Options) -> Result<(), String> {
        let bridge = options.bridge.as_deref().ok_or("admission: missing prebuilt bridge")?;
        if !production::selected(bridge) {
            return Err("admission: requires the prebuilt production echo-bridge".into());
        }
        let private = Root::new()?;
        self.root.clone_from(&private.0);
        self.private = Some(private);
        let (peer, ready) = open_peer(&options.python, &self.root).await?;
        self.peer = Some(peer);
        let origin = ready["origin"].as_str().ok_or("admission: missing issuer")?;
        let port = ready["wyoming_port"]
            .as_u64()
            .and_then(|p| u16::try_from(p).ok())
            .ok_or("admission: missing Wyoming port")?;
        let (wire, _) = tokio::sync::watch::channel(m3::wire::Ledger::default());
        self.live = Some(m3::live::Live::bind(&options.python, wire, m3::CutOrder::DoneFirst).await?);
        let live = self.live.as_ref().ok_or("admission: missing provider")?;
        let mut command = Command::new(bridge);
        m3::configure(&mut command, &self.root, port, &live.origin)?;
        configure(&self.root, origin)?;
        command.args(["--sim-epoch", &EPOCH.to_string()]);
        self.bridge = Some(Process::start_bridge(&mut command, true)?);
        self.bridge()?.expect("bridge.ready").await?;
        self.advance(500).await?;
        self.peer()?.send(&json!({"action":"ready"})).await?;
        self.peer()?.expect("gateway.ready").await?;
        Ok(())
    }

    async fn start(&mut self) -> Result<(), String> {
        self.peer()?.send(&json!({"action":"start"})).await?;
        self.peer()?.expect("capture.sent").await?;
        let elapsed = self.wait_with_clock("capture.ready", 1800).await?;
        self.advance(2000 - elapsed).await?;
        self.peer()?.send(&json!({"action":"started"})).await?;
        let reply = self.peer()?.expect("gateway.started").await?;
        let reports = replies(&reply, 1)?;
        let payload = answer(&reports[0], "start-session", "LISTENING")?;
        let session = payload["sessionId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("admission: missing session ID")?;
        self.session = Some(session.to_owned());
        self.finish_media_setup().await
    }

    async fn finish_media_setup(&mut self) -> Result<(), String> {
        // The reply can precede completion of bridge-side media setup.
        let live = self.live.as_ref().ok_or("admission: missing provider")?;
        let mut observations = live.observed.subscribe();
        while !self
            .trace(false)?
            .records
            .iter()
            .any(|row| row["event"] == "call.live_connected")
        {
            observations
                .changed()
                .await
                .map_err(|_| "admission: provider observation unavailable")?;
            if let Some(error) = &observations.borrow_and_update().failure {
                return Err(error.clone());
            }
            self.advance(20).await?;
        }
        Ok(())
    }

    async fn end(&mut self, artifacts: &mut Artifacts) -> Result<(), String> {
        let session = self
            .session
            .clone()
            .ok_or("admission: start-session did not return its ID")?;
        self.peer()?.send(&json!({"action":"end","session_id":session})).await?;
        self.peer()?.send(&json!({"action":"ended"})).await?;
        let outcome = self.peer()?.expect("gateway.ended").await?;
        let reports = replies(&outcome, 2)?;
        let started = answer(&reports[0], "start-session", "LISTENING")?;
        answer(&reports[1], "end-session", "IDLE")?;
        let reports = outcome["ended"]
            .as_array()
            .ok_or("admission: missing terminal report")?;
        if reports.len() != 1 || started["sessionId"] != session || reports[0]["target"]["value"] != DEVICE {
            return Err("admission: expected one terminal report for the admitted device session".into());
        }
        let ended = &reports[0]["payload"];
        if ended["sessionId"] != session || ended["origin"] != "REMOTE" || ended["reason"] != "REMOTE" {
            return Err("admission: terminal session, origin or reason did not match explicit remote end".into());
        }
        if outcome["pipelines"] != 1 || outcome["ends"] != 1 || outcome["open_runs"] != 0 {
            return Err("admission: expected one pipeline, one hassmic-end and zero open device runs".into());
        }
        let trace = self.wait_trace("bridge.run_completed").await?;
        let end_ms = lifecycle(&trace)?;
        artifacts.event(
            "sim.remote_admission",
            None,
            Some(&format!(
                "final_reports=2 start_state=LISTENING end_state=IDLE same_session=true ended_reports=1 \
                 origin=REMOTE reason=REMOTE pipelines=1 hassmic_end=1 open_runs=0 end_duration_ms={end_ms}"
            )),
        )?;
        artifacts.checks.insert("remote_admission".into(), true);
        self.ended = true;
        Ok(())
    }

    async fn advance(&mut self, milliseconds: u64) -> Result<(), String> {
        step_clock(self.bridge()?, milliseconds).await
    }

    async fn wait_with_clock(&mut self, event: &str, bound: u64) -> Result<u64, String> {
        let bridge = self.bridge.as_mut().ok_or("admission: missing bridge")?;
        let peer = self.peer.as_mut().ok_or("admission: missing loopback peers")?;
        let ready = peer.expect(event);
        tokio::pin!(ready);
        // The gateway coalesces state changes over 250 ms of bridge time.
        // Keep the same read pending while moving the injected clock.
        let mut elapsed = 0;
        while elapsed < bound {
            let advance = step_clock(bridge, 20);
            tokio::pin!(advance);
            tokio::select! {
                result = &mut ready => {
                    result?;
                    advance.await?;
                    return Ok(elapsed + 20);
                }
                result = &mut advance => result?,
            }
            elapsed += 20;
        }
        Err(format!("admission: missing {event} by {bound} ms of fake time"))
    }

    fn peer(&mut self) -> Result<&mut Process, String> {
        self.peer.as_mut().ok_or("admission: missing loopback peers".into())
    }

    fn bridge(&mut self) -> Result<&mut Process, String> {
        self.bridge.as_mut().ok_or("admission: missing bridge".into())
    }

    fn trace(&self, complete: bool) -> Result<Trace, String> {
        let mut trace = Trace::default();
        trace.append(&fs::read(self.root.join("bridge.private.jsonl")).map_err(|_| "admission: trace unavailable")?)?;
        if complete {
            trace.finish()?;
        }
        Ok(trace)
    }

    async fn wait_trace(&self, event: &str) -> Result<Trace, String> {
        loop {
            let trace = self.trace(false)?;
            if trace.records.iter().any(|row| row["event"] == event) {
                return Ok(trace);
            }
            if trace
                .records
                .iter()
                .any(|row| matches!(row["event"].as_str(), Some("bridge.error" | "bridge.recovering")))
            {
                return Err(format!("admission: bridge lost the run before {event}"));
            }
            tokio::task::yield_now().await;
        }
    }

    async fn close(&mut self, artifacts: &mut Artifacts) -> Result<(), String> {
        let mut failures = Vec::new();
        if let Some(live) = &self.live {
            live.prepare_close();
        }
        if let Some(mut bridge) = self.bridge.take() {
            if let Err(error) = bridge.close().await {
                failures.push(format!("{error}; {}", bridge.exit_summary()));
            }
            failures.extend(self.retain(artifacts).err());
        }
        if let Some(live) = self.live.take() {
            failures.extend(live.close().await.err());
        }
        if let Some(mut peer) = self.peer.take() {
            failures.extend(peer.close().await.err());
        }
        self.private.take();
        if !self.ended {
            failures.push("admission: explicit end was not witnessed before shutdown".into());
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("; "))
        }
    }

    fn retain(&self, artifacts: &mut Artifacts) -> Result<(), String> {
        let trace = self.trace(true)?;
        fs::copy(
            self.root.join("bridge.private.jsonl"),
            artifacts.root.join("session.trace.jsonl"),
        )
        .map_err(|_| "admission: cannot retain payload-free trace")?;
        artifacts.evidence.push("session.trace.jsonl".into());
        lifecycle(&trace)?;
        Ok(())
    }
}

async fn step_clock(bridge: &mut Process, milliseconds: u64) -> Result<(), String> {
    bridge
        .send(&json!({"action":"advance_clock","milliseconds":milliseconds}))
        .await?;
    if bridge.expect("bridge.clock_advanced").await?["milliseconds"] != milliseconds {
        return Err("admission: incorrect fake clock receipt".into());
    }
    Ok(())
}

pub(super) fn replies(outcome: &Value, count: usize) -> Result<&[Value], String> {
    outcome["reports"]
        .as_array()
        .filter(|rows| rows.len() == count)
        .map(Vec::as_slice)
        .ok_or_else(|| format!("admission: expected {count} correlated final replies"))
}

pub(super) fn answer<'a>(report: &'a Value, command: &str, state: &str) -> Result<&'a Value, String> {
    let request = format!("admission-{}", command.trim_end_matches("-session"));
    if report["header"]["name"] != format!("{command}-response")
        || report["target"]["value"] != DEVICE
        || report["context"]["correlationToken"] != request
        || report["payload"]["state"] != state
    {
        return Err(format!(
            "admission: expected {command} final reply correlated to {request} with state {state}"
        ));
    }
    Ok(&report["payload"])
}

fn lifecycle(trace: &Trace) -> Result<u64, String> {
    let expected = [
        json!("wyoming.run_started"),
        json!("run.started"),
        json!("endpoint.session_started {reason: requested}"),
        json!("wyoming.run_ended"),
        json!("bridge.run_completed"),
    ];
    selectors::check(&trace.records, &selectors::parse(&expected)?, None)?;
    let command_ms = |command, ceiling| {
        let mut rows = trace
            .records
            .iter()
            .filter(|r| r["event"] == "endpoint.command" && r["name"] == command);
        let ms = rows
            .next()
            .filter(|r| r["code"] == "OK")
            .and_then(|r| r["duration_ms"].as_u64());
        ms.filter(|ms| *ms <= ceiling && rows.next().is_none())
            .ok_or_else(|| format!("admission: expected one successful {command} audit within {ceiling} ms"))
    };
    command_ms("start-session", 2500)?;
    command_ms("end-session", 1000)
}

pub(super) async fn open_peer(python: &str, root: &Path) -> Result<(Process, Value), String> {
    let scope = echo_contracts::endpoint::ENDPOINT_SCOPES.join(" ");
    let mut peer = Process::start(
        Command::new(python)
            .args(["-u", "-c", include_str!("peer.py")])
            .arg(root)
            .args([DEVICE, &scope]),
    )?;
    let ready = peer.expect("peers.ready").await?;
    Ok((peer, ready))
}

pub(super) fn configure(root: &Path, origin: &str) -> Result<(), String> {
    let path = root.join("configured.private/bridge.toml");
    let config = fs::read_to_string(&path).map_err(|_| "admission: missing configuration")?;
    let home = root.join("portos");
    let settings = root.join("agent-home");
    fs::create_dir(&settings).map_err(|_| "admission: cannot create settings home")?;
    let resource = format!("{origin}/mcp");
    let mcp = format!(
        "[mcp]\nstate_dir='{}'\noperator_listen='127.0.0.1:0'\n[[mcp.server]]\nname='portos'\nurl='{resource}'\nauth='portos_device_code'\n",
        home.display()
    );
    let gateway = origin.replacen("https://", "wss://", 1);
    let config = config
        .replace("[mcp]\nserver = []\n", &mcp)
        .replace("payloads = true", "payloads = false");
    fs::write(path, format!("{config}\nca_file='{}'\n[portos_endpoint]\nenabled=true\ndevice_name='{NAME}'\nremote_mic=true\napi_base='{origin}'\ngateway_url='{gateway}/devices/{{authLinkId}}'\n[clock]\nservers=[]\n[home]\ndir='{}'\n",
        root.join("endpoint.crt").display(), settings.display())).map_err(|_| "admission: cannot write configuration")?;
    seed_installation(
        &home,
        origin,
        &resource,
        &echo_contracts::endpoint::ENDPOINT_SCOPES.join(" "),
    )
}

fn seed_installation(home: &Path, origin: &str, resource: &str, scope: &str) -> Result<(), String> {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use p256::{ecdsa::SigningKey, elliptic_curve::Generate};
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

    let install = home.join("portos-endpoint");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&install)
        .map_err(|_| "admission: cannot create private fixture state")?;
    let key = SigningKey::generate();
    let point = key.verifying_key().to_sec1_point(false);
    let bytes = point.as_bytes();
    let x = URL_SAFE_NO_PAD.encode(&bytes[1..33]);
    let y = URL_SAFE_NO_PAD.encode(&bytes[33..65]);
    let d = URL_SAFE_NO_PAD.encode(key.to_bytes());
    let pairing = format!("{x}.{y}");
    let state = [
        (
            home.join("grant.json"),
            json!({"version":1,"issuer":origin,"resource":resource,
            "client_id":"admission-client","registration":{"name":"Echo Bridge","scope":scope},
            "private_key_jwk":{"kty":"EC","crv":"P-256","x":x,"y":y,"d":d},
            "grant_generation":0,"grant":{"access_token":"synthetic-initial-access","refresh_token":"synthetic-initial-refresh",
                "expires_at_unix":EPOCH+3600,"scope":scope,"resources":[resource, origin]}}),
        ),
        (
            install.join("registration.json"),
            json!({"version":1,"deviceId":DEVICE,"installation":{
            "authLinkId":"admission-link","endpointId":"admission-route","deviceName":NAME,"pairing":pairing}}),
        ),
        (
            install.join("route.json"),
            json!({"pluginId":echo_contracts::endpoint::ECHO_PLUGIN_ID}),
        ),
    ];
    for (path, value) in state {
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(|_| "admission: cannot create fixture record")?;
        serde_json::to_writer(file, &value).map_err(|_| "admission: cannot write fixture record")?;
    }
    Ok(())
}
