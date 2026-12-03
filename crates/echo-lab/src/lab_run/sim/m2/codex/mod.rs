//! Pinned-server M2 success path; the provider and its media endpoint are local.
pub(in crate::lab_run::sim) mod config;
#[cfg(test)]
mod lifecycle;
pub(in crate::lab_run::sim) mod provider;
pub(super) mod rejection;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod timing;
pub(in crate::lab_run::sim) mod tone;
#[cfg(test)]
mod wake;

use super::{
    DEADLINE, oracle,
    process_trace::{self, ProcessTrace},
};
use crate::lab_run::{
    run_options::Options,
    sim::{
        controlled,
        process::{self, Process},
        production::Screen,
        trace::Trace,
    },
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const LIVE_IDLE_ADVANCE_MS: u64 = 120_000;

#[derive(Default)]
struct Case {
    #[cfg(test)]
    check_deprecations: Option<bool>,

    earcon: bool,
    fixture: Option<Vec<u8>>,
    host: Option<Process>,
    relay: Option<crate::lab_run::sim::m4::wire::Relay>,
    playback: Value,
    clock: Value,
    bridge: Option<Process>,
    codex_children: Option<usize>,
    process_trace: Option<ProcessTrace>,
    provider: Option<provider::Provider>,
    collector: Option<tokio::task::JoinHandle<Result<(), String>>>,
    frames: Arc<Mutex<Vec<Value>>>,
    root: Option<config::Root>,
    trace: Trace,
    trace_path: PathBuf,
}

impl Case {
    async fn start(&mut self, options: &Options) -> Result<(), String> {
        let mut command = process::host(&options.python);
        command.arg("--finite");
        self.host = Some(Process::start(&mut command)?);
        let host = self.host.as_mut().ok_or("m2: missing host")?;
        let address = process::admit_host(
            &mut vec![],
            host_ready(host),
            process::readiness_deadline(),
            process::connect,
        )
        .await?;
        self.start_bridge(options, address.port(), None).await?;
        let host = self.host.as_mut().ok_or("m2: missing host")?;
        host.send(&json!({"action":"registered"})).await?;
        host.expect("host.ack").await?;
        Ok(())
    }

    async fn start_bridge(&mut self, options: &Options, port: u16, ca: Option<&Path>) -> Result<(), String> {
        self.root = Some(config::Root::new()?);
        let root = self.root.as_ref().ok_or("m2: missing private root")?;
        if self.trace_path.as_os_str().is_empty() {
            self.trace_path = root.0.join("trace");
        }
        if self.provider.is_none() {
            self.provider = Some(provider::Provider::start(&options.python).await?);
        }
        let origin = &self.provider.as_ref().ok_or("m2: missing provider")?.origin;
        let (mut command, trace) = ProcessTrace::command_for(options.bridge.as_deref().ok_or("m2: missing bridge")?)?;
        self.process_trace = trace;
        let address = ([127, 0, 0, 1], port).into();
        let relay = if let Some(fixture) = self.fixture.clone() {
            crate::lab_run::sim::m4::wire::Relay::bind_fixture(address, fixture).await?
        } else {
            crate::lab_run::sim::m4::wire::Relay::bind_reply(address).await?
        };
        let port = relay.address.port();
        self.relay = Some(relay);
        config::configure(&mut command, &root.0, port, origin, &self.trace_path, ca)?;
        if !self.earcon {
            // Existing reply-only component fixtures retain their baseline.
            config::disable_earcon(&root.0)?;
        }
        let observed = false;
        #[cfg(test)]
        let observed = observed || self.observe_deprecations(&root.0)?;
        self.bridge
            .insert(Process::start_bridge(&mut command, observed)?)
            .expect("bridge.ready")
            .await?;
        if self.process_trace.is_none() {
            let pid = self
                .bridge
                .as_ref()
                .and_then(Process::id)
                .ok_or("m2: missing bridge PID")?;
            self.codex_children = Some(config::child_count(pid)?);
            if self.codex_children.is_some_and(|count| count != 0) {
                return Err("m2: embedded bridge owns a child process".into());
            }
        }
        self.open_screen().await
    }

    #[cfg(test)]
    fn observe_deprecations(&self, root: &Path) -> Result<bool, String> {
        if self.check_deprecations == Some(true) {
            use std::io::Write as _;
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(root.join("bridge.toml"))
                .map_err(|_| "m2: cannot open legacy config fixture")?;
            writeln!(file, "launch = 'standalone'\nbinary = 'absent-private-legacy-binary'")
                .map_err(|_| "m2: cannot add retired fixture keys")?;
        }
        Ok(self.check_deprecations.is_some())
    }

    async fn open_screen(&mut self) -> Result<(), String> {
        self.trace = read_trace(&self.trace_path)?;
        let address = self
            .trace
            .records
            .iter()
            .find(|r| r["event"] == "screen.listening")
            .and_then(|r| r["address"].as_str())
            .ok_or("m2: missing screen address")?
            .parse()
            .map_err(|_| "m2: invalid screen address")?;
        let mut screen = Screen::connect(address, true).await?;
        self.frames
            .lock()
            .map_err(|_| "m2: frame lock")?
            .push(screen.current()?);
        let frames = self.frames.clone();
        self.collector = Some(tokio::spawn(async move {
            loop {
                match screen.next().await {
                    Ok(frame) => frames.lock().map_err(|_| "m2: frame lock")?.push(frame),
                    Err(error) if error == "screen: stream ended" => return Ok(()),
                    Err(error) => return Err(error),
                }
            }
        }));
        Ok(())
    }

    async fn exercise(&mut self, utterance: &Path) -> Result<(), String> {
        let pcm = finite_pcm(utterance)?;
        let host = self.host.as_mut().ok_or("m2: missing host")?;
        host.send(&json!({"action":"finite","pcm":pcm})).await?;
        host.expect("host.ack").await?;
        self.settle().await?;
        let host = self.host.as_mut().ok_or("m2: missing host")?;
        host.send(&json!({"action":"playback","wake_earcon":self.earcon}))
            .await?;
        let playback = host.expect("host.ack").await?;
        if self.earcon && (playback["earcon_pcm_bytes"] != 7680 || playback["total_pcm_bytes"] != 17280) {
            return Err("m2: expected complete host earcon and reply".into());
        }
        self.playback = self
            .relay
            .as_ref()
            .ok_or("m2: missing relay")?
            .timing()
            .audible_reply(&playback)?;
        self.playback["playout_clock"] = self.clock.clone();
        Ok(())
    }

    async fn settle(&mut self) -> Result<(), String> {
        let mut done = false;
        let mut transcript = false;
        let mut tail = false;
        let mut released = false;
        while !done {
            self.provider.as_mut().ok_or("m2: missing provider")?.tick().await?;
            if !released && connected(&self.clock) {
                // Freeze before authorizing any RTP, including the first burst.
                released = true;
                self.provider.as_ref().ok_or("m2: missing provider")?.reply().await?;
            }
            let played = self.relay.as_ref().ok_or("m2: missing relay")?.timing().played;
            if played >= 2880 && !tail {
                self.provider.as_ref().ok_or("m2: missing provider")?.tail().await?;
                tail = true;
            }
            // Nine frames prove all eleven packets reached the real converter.
            // Transcript completion flushes its held final frame.
            if played >= 8640 && !transcript {
                self.provider
                    .as_mut()
                    .ok_or("m2: missing provider")?
                    .transcripts()
                    .await?;
                transcript = true;
            }
            done = collect_playout(
                self.bridge.as_mut().ok_or("m2: missing bridge")?,
                &mut self.clock,
                if released && played < 9600 { 0 } else { 20 },
            )
            .await?
            .is_some();
        }
        self.relay
            .as_ref()
            .ok_or("m2: missing relay")?
            .wait_session(1, 1)
            .await?;
        // Keep the remote's socket alive but stop its RTP driver before closing
        // the production media owner. The pin's sideband stays until idle stop.
        self.provider.as_mut().ok_or("m2: missing provider")?.quiesce().await?;
        advance(self.bridge.as_mut().ok_or("m2: missing bridge")?, LIVE_IDLE_ADVANCE_MS).await?;
        self.bridge
            .as_mut()
            .ok_or("m2: missing bridge")?
            .expect("bridge.ready")
            .await?;
        Ok(())
    }

    async fn close_relay(&mut self, errors: &mut Vec<String>) {
        if let Some(relay) = self.relay.take() {
            errors.extend(relay.close().await.err());
        }
    }

    async fn close(&mut self) -> Result<Value, String> {
        let mut errors = vec![];
        if let Some(provider) = &self.provider {
            errors.extend(provider.quiesce().await.err());
        }
        let mut bridge = self.bridge.take();
        let trace = self.process_trace.take();
        errors.extend(
            process_trace::close_bridge(bridge.as_mut(), trace, &mut self.codex_children)
                .await
                .err(),
        );
        #[cfg(test)]
        if let Some(legacy) = self.check_deprecations {
            let expected = if legacy {
                "one warning each for codex.launch and codex.binary"
            } else {
                "empty"
            };
            if bridge.as_ref().map(Process::stderr_summary) != Some(expected) {
                errors.push("m2: unexpected retired Codex key diagnostics".into());
            }
        }
        if let Some(collector) = self.collector.take() {
            errors.extend(
                collector
                    .await
                    .map_err(|_| "m2: screen collector failed".to_owned())
                    .and_then(|r| r)
                    .err(),
            );
        }
        let mut observed = Value::Null;
        if let Some(provider) = self.provider.take() {
            match provider.close().await {
                Ok(snapshot) => observed = snapshot,
                Err(error) => errors.push(error),
            }
        }
        if let Some(mut host) = self.host.take() {
            errors.extend(host.close().await.err());
        }
        self.close_relay(&mut errors).await;
        if self.trace_path.is_file() {
            self.trace = read_trace(&self.trace_path)?;
        }
        if errors.is_empty() {
            Ok(observed)
        } else {
            Err(errors.join("; "))
        }
    }
}

pub(super) async fn run(options: &Options, root: &Path, utterance: &Path) -> (Value, Result<(), String>) {
    let mut state = Case {
        earcon: true,
        fixture: finite_pcm(utterance).ok(),
        ..Case::default()
    };
    let output = root.join("private-success");
    let result = controlled(
        async {
            std::fs::create_dir(&output).map_err(|_| "m2: cannot own case directory")?;
            state.trace_path = output.join("bridge.private.jsonl");
            state.start(options).await?;
            state.exercise(utterance).await?;
            if std::env::var(echo_bridge::world_witness::TRACE_TICK_ENV).as_deref() == Ok("1") {
                let elapsed_ms = state.clock["epoch_ms"]
                    .as_u64()
                    .and_then(|epoch| epoch.checked_add(LIVE_IDLE_ADVANCE_MS))
                    .ok_or("m2: missing idle trace epoch")?;
                witness_trace_tick(
                    state.bridge.as_mut().ok_or("m2: missing bridge")?,
                    &state.trace_path,
                    elapsed_ms,
                )
                .await?;
            }
            Ok(())
        },
        options.cancel.as_deref(),
        tokio::time::Instant::now() + DEADLINE,
    )
    .await;
    let closed = state.close().await;
    let observed = closed.as_ref().cloned().unwrap_or(Value::Null);
    let measured = json!({"case":"success", "runtime":"codex", "credential_mode":"api_key",
        "calls":observed["calls"].as_array().map(Vec::len),
        "provider_wire":provider::valid(&observed), "refreshes":0, "provider":observed,
        "frames":state.frames.lock().ok().map(|f| f.clone()), "trace":state.trace.records,
        "reply_pcm":state.playback, "playout_clock":state.clock, "codex_children":state.codex_children});
    let cleanup = if state.trace_path.is_file() {
        std::fs::remove_file(&state.trace_path)
            .and_then(|()| std::fs::remove_dir(&output))
            .map_err(|_| "m2: case directory cleanup".to_owned())
    } else if output.is_dir() {
        std::fs::remove_dir(&output).map_err(|_| "m2: case directory cleanup".into())
    } else {
        Ok(())
    };
    let result = result
        .and(closed.map(|_| ()))
        .and(cleanup)
        .and_then(|()| oracle::check(&measured));
    (measured, result)
}

async fn witness_trace_tick(bridge: &mut Process, path: &Path, elapsed_ms: u64) -> Result<(), String> {
    let expected = format!(
        "{{\"corrected\":false,\"elapsed_ms\":{elapsed_ms},\"event\":\"clock.offset\",\"hosts\":0,\"provider_auth_mode\":\"api_key\",\"reason\":\"unreachable\",\"servers\":1,\"synced\":false}}\n"
    );
    let expected = expected.as_bytes();
    let read = || std::fs::read(path).map_err(|_| "m2: missing trace tick file");
    let before = read()?;
    for held in [true, false] {
        bridge
            .send(&json!({"action":"trace_writer_fixture","held":held}))
            .await?;
        let observed = bridge.expect("bridge.trace_writer").await?;
        if observed["held"] != held || read()? != before {
            return Err("m2: trace changed before the tick".into());
        }
    }
    if advance(bridge, 100).await? {
        return Err("m2: unexpected run during the trace tick".into());
    }
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let bytes = read()?;
            let suffix = bytes
                .strip_prefix(before.as_slice())
                .ok_or("m2: prior trace bytes changed")?;
            if suffix == expected {
                read_trace(path)?;
                return Ok(());
            }
            if !expected.starts_with(suffix) {
                return Err("m2: trace tick wrote unexpected bytes".into());
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .map_err(|_| "m2: trace row did not flush on the first tick")?
}

fn read_trace(path: &Path) -> Result<Trace, String> {
    let trace = running_trace(path)?;
    trace.finish()?;
    Ok(trace)
}

/// The bridge writes a record and its newline separately. While it runs, an
/// unterminated tail is not yet a record; `read_trace` rejects it once collected.
fn running_trace(path: &Path) -> Result<Trace, String> {
    let mut trace = Trace::default();
    trace.append(&std::fs::read(path).map_err(|_| "m2: missing bridge trace")?)?;
    Ok(trace)
}

async fn host_ready(host: &mut Process) -> Result<Value, String> {
    let value = host.line().await?;
    match value["event"].as_str() {
        Some("host.ready") => Ok(value),
        Some("host.failed") => Err("m2: pinned hassmic-host startup failed before readiness".into()),
        _ => Err("m2: unexpected hassmic-host startup observation".into()),
    }
}

fn finite_pcm(utterance: &Path) -> Result<Vec<u8>, String> {
    let original = super::super::observers::bytes(utterance, 4096, "m2 utterance")?;
    if original.is_empty() || !original.len().is_multiple_of(2) {
        return Err("m2: invalid PCM utterance".into());
    }
    // The host consumes native 50ms blocks (1600 PCM16 bytes). Repeat the
    // nominated waveform, as the old continuous fixture did, without keeping
    // the capture source open indefinitely or padding the utterance with silence.
    let mut pcm = original.clone();
    while !pcm.len().is_multiple_of(1600) {
        if pcm.len() + original.len() > 4096 {
            return Err("m2: utterance cannot fill finite host blocks".into());
        }
        pcm.extend_from_slice(&original);
    }
    Ok(pcm)
}

async fn advance(bridge: &mut Process, milliseconds: u64) -> Result<bool, String> {
    bridge
        .send(&json!({"action":"advance_clock","milliseconds":milliseconds}))
        .await?;
    let mut completed = false;
    loop {
        let row = bridge.line().await?;
        match row["event"].as_str() {
            Some("bridge.clock_advanced") if row["milliseconds"] == milliseconds => return Ok(completed),
            Some("bridge.run_completed") if row["run_id"] == "run-1" => completed = true,
            _ => return Err("m2: unexpected bridge observation while advancing clock".into()),
        }
    }
}

/// Hold fake time while collecting a bounded reply from external processes.
/// Process scheduling latency must not manufacture a gap in simulated audio.
pub(in crate::lab_run::sim) async fn collect_playout(
    bridge: &mut Process,
    clock: &mut Value,
    milliseconds: u64,
) -> Result<Option<Value>, String> {
    collect_playout_for(bridge, clock, milliseconds, "run-1").await
}

pub(in crate::lab_run::sim) async fn collect_playout_for(
    bridge: &mut Process,
    clock: &mut Value,
    milliseconds: u64,
    run_id: &str,
) -> Result<Option<Value>, String> {
    collect_run_playout(bridge, clock, milliseconds, run_id, false).await
}

pub(in crate::lab_run::sim) async fn collect_run_playout(
    bridge: &mut Process,
    clock: &mut Value,
    milliseconds: u64,
    run_id: &str,
    allow_ready: bool,
) -> Result<Option<Value>, String> {
    bridge
        .send(&json!({"action":"advance_playout","milliseconds":milliseconds}))
        .await?;
    let mut completed = None;
    loop {
        let row = bridge.line().await?;
        match row["event"].as_str() {
            Some("bridge.run_completed") if row["run_id"] == run_id => completed = Some(row),
            Some("bridge.ready") if allow_ready => (),
            Some("bridge.clock_advanced") if row["milliseconds"] == milliseconds => {
                let previous = clock["epoch_ms"].as_u64().unwrap_or(0);
                if row["epoch_ms"].as_u64() != previous.checked_add(milliseconds) {
                    return Err("playout: clock receipt epoch mismatch".into());
                }
                if clock.is_null() {
                    *clock = json!({"pcm":[],"states":[]});
                }
                clock["epoch_ms"] = row["epoch_ms"].clone();
                collect_observations(clock, &row)?;
                return Ok(completed);
            }
            event => return Err(format!("playout: unexpected bridge clock observation {event:?}")),
        }
    }
}

fn collect_observations(clock: &mut Value, row: &Value) -> Result<(), String> {
    if clock["earcon_pcm"].is_null() {
        clock["earcon_pcm"] = json!([]);
    }
    let pcm = row["pcm"].as_array().ok_or("playout: missing receipt observations")?;
    for frame in pcm {
        let key = match frame["source"].as_str() {
            Some("reply") => "pcm",
            Some("earcon") => "earcon_pcm",
            _ => return Err("playout: unknown PCM source".into()),
        };
        clock[key]
            .as_array_mut()
            .ok_or("playout: malformed stored clock")?
            .push(frame.clone());
    }
    let states = row["states"]
        .as_array()
        .ok_or("playout: missing receipt observations")?;
    clock["states"]
        .as_array_mut()
        .ok_or("playout: malformed stored clock")?
        .extend(states.iter().cloned());
    Ok(())
}

fn connected(clock: &Value) -> bool {
    clock["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|row| row["state"]["state"] == "connected"))
}
