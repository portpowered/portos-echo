//! T3 durable wake through a real bridge restart and the loopback provider.
use super::{duplex::World, oracle, provider::Control, wake};
use crate::lab_run::{
    Driver, Step,
    run_options::Options,
    run_report::Artifacts,
    sim::{selectors, trace::Trace},
};
use serde_json::{Value, json};
use std::{fs::OpenOptions, io::Write as _, path::Path};

pub const ID: &str = echo_lab_core::scenario_ids::WAKE_TIMER_DURABLE;
const EPOCH: u64 = 1_796_626_200; // 2026-12-07 06:50 UTC
pub(super) const DELAY_SECONDS: u64 = 600;
pub(super) const LABEL: &str = "Synthetic restart timer";
pub(super) const PROMPT: &str = "Synthetic durable timer marker.";

pub struct DurableTimer<'a> {
    options: &'a Options,
    runtime: tokio::runtime::Runtime,
    armed: Option<(World, u64)>,
    trace: Option<Trace>,
}

impl<'a> DurableTimer<'a> {
    pub fn new(options: &'a Options) -> Result<Self, String> {
        if options.scenarios.len() != 1 {
            return Err("durable timer: expected one scenario".into());
        }
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|_| "durable timer: runtime unavailable")?;
        Ok(Self {
            options,
            runtime,
            armed: None,
            trace: None,
        })
    }
}

impl Driver for DurableTimer<'_> {
    fn execute(&mut self, step: &Step, _: usize, _: Option<&Step>, artifacts: &mut Artifacts) -> Result<(), String> {
        match step {
            Step::Press(key) if key == "wake" && self.armed.is_none() && self.trace.is_none() => {
                self.armed = Some(
                    self.runtime
                        .block_on(async {
                            tokio::time::timeout(crate::lab_run::sim::RUN_LIVENESS, arm(self.options, artifacts)).await
                        })
                        .map_err(|_| "durable timer: arm timed out")??,
                );
            }
            Step::Restart { process, count: 1, .. } if process == "bridge" => {
                let (world, armed_at) = self
                    .armed
                    .take()
                    .ok_or("durable timer: restart requires an acknowledged timer")?;
                self.trace = Some(
                    self.runtime
                        .block_on(async {
                            tokio::time::timeout(
                                crate::lab_run::sim::RUN_LIVENESS,
                                restart(world, armed_at, self.options, artifacts),
                            )
                            .await
                        })
                        .map_err(|_| "durable timer: restart or delivery timed out")??,
                );
            }
            Step::Trace(values) => {
                let trace = self
                    .trace
                    .as_ref()
                    .ok_or("durable timer: expected post-restart trace")?;
                selectors::check(&trace.records, &selectors::parse(values)?, Some("run-1"))?;
            }
            _ => return Err("durable timer: expected wake, one bridge restart and trace checks".into()),
        }
        Ok(())
    }

    fn close(&mut self, artifacts: &mut Artifacts) -> Result<(), String> {
        if let Some((mut world, _)) = self.armed.take() {
            self.runtime.block_on(async {
                let trace = wake::retain_trace(&mut world, artifacts);
                trace.and(world.close().await.map(|_| ()))
            })?;
        }
        Ok(())
    }
}

pub(super) fn utc(root: &Path) -> Result<(), String> {
    let mut config = OpenOptions::new()
        .append(true)
        .open(root.join("configured.private/bridge.toml"))
        .map_err(|_| "durable timer: missing private config")?;
    writeln!(config, "time_zone = 'UTC'").map_err(|_| "durable timer: cannot configure time zone".into())
}

pub(super) async fn arm(options: &Options, artifacts: &Artifacts) -> Result<(World, u64), String> {
    let script = json!([[{"call":"set_timer", "arguments":{"in_seconds":DELAY_SECONDS, "label":LABEL, "prompt":PROMPT}},
        {"call":"end_session", "arguments":{}}, {"silent":true}]]);
    let mut world = World::start_configured(
        options,
        artifacts.root.join("timer.private"),
        &script,
        utc,
        false,
        Some(EPOCH),
    )
    .await?;
    world.satellite.wake().await?;
    world.connected().await?;
    // Align the fake wall clock to a whole second so the next process can
    // start at exactly the provider's arm time through the existing guard.
    world.step((1_000 - world.epoch() % 1_000) % 1_000).await?;
    if world.epoch() >= 60_000 {
        return Err("durable timer: fixture arm crossed its expected clock minute".into());
    }
    let armed_at = EPOCH + world.epoch() / 1_000;
    world.provider.control(Control::Delegate(0)).await?;
    world
        .wait("timer tool output", |world| world.provider.count("models") >= 2, 0)
        .await?;
    let observed = world.provider.observed.borrow();
    let output = observed["models"][1]["outputs"]
        .as_array()
        .and_then(|outputs| match outputs.as_slice() {
            [output] => oracle::decode(output),
            _ => None,
        });
    if output != Some(json!({"id":"w_1", "label":LABEL, "due":"07:00 Mon, UTC", "in":"10 min"})) {
        return Err("durable timer: wrong provider arm result".into());
    }
    drop(observed);
    world
        .wait("armed call ended", |world| world.count("bridge.run_completed") == 1, 20)
        .await?;
    Ok((world, armed_at))
}

async fn restart(world: World, armed_at: u64, options: &Options, artifacts: &mut Artifacts) -> Result<Trace, String> {
    let text = format!(
        "[Wake w_1 · timer \"{LABEL}\" · fired 07:00 · armed 06:50 by the runner]\n{PROMPT}\n(set 06:50 Mon, UTC, label {LABEL})"
    );
    let script = json!({"remote_start":{"text":text}});
    let (mut world, before, first_trace) = world
        .restart(options, &script, utc, armed_at)
        .await
        .map_err(|error| format!("durable timer: restart failed: {error}"))?;
    if before["calls"] != 1 || count(&first_trace, "wake.delivered") != 0 {
        return Err("durable timer: expected one accepted arm and no delivery before restart".into());
    }
    let deadline = DELAY_SECONDS * 1_000;
    // Leave the shared World tick floor clear at the exact timer deadline.
    let before_due = deadline - 200;
    world.step(before_due).await?;
    if world.epoch() != before_due || count(&world.trace, "run.started") != 0 {
        return Err("durable timer: restarted bridge did not stay idle until the deadline".into());
    }
    world.step(deadline - before_due).await?;
    world
        .wait("persisted wake delivery", |world| world.count("wake.delivered") == 1, 0)
        .await?;
    let playback = wake::playback(&mut world).await;
    if playback.is_err() {
        wake::retain_trace(&mut world, artifacts)?;
    }
    let closed = world.close().await;
    playback?;
    let (snapshot, trace) =
        closed.map_err(|error| format!("durable timer: restarted bridge cleanup failed: {error}"))?;
    wake::save_trace(&trace, &artifacts.root)?;
    artifacts.evidence.push("wake.trace.jsonl".into());
    verify(artifacts, &first_trace, &trace, &snapshot, deadline)?;
    Ok(trace)
}

fn count(trace: &Trace, event: &str) -> usize {
    trace.records.iter().filter(|row| row["event"] == event).count()
}

fn verify(
    artifacts: &mut Artifacts,
    before: &Trace,
    after: &Trace,
    snapshot: &Value,
    deadline: u64,
) -> Result<(), String> {
    if snapshot["calls"] != 1
        || snapshot["sidebands"] != 1
        || snapshot["external"] != 0
        || snapshot["wake_items"] != 1
        || snapshot["wake_agent_inputs"] != 1
        || count(after, "run.started") != 1
        || count(after, "wake.delivered") != 1
        || count(after, "wake.missed") != 0
    {
        return Err("durable timer: expected one new call and one stored wake in its first text".into());
    }
    if before
        .records
        .iter()
        .chain(&after.records)
        .any(|row| row.to_string().contains(PROMPT))
    {
        return Err("durable timer: stored prompt leaked into the trace".into());
    }
    let delivered = after.records.iter().find(|row| row["event"] == "wake.delivered");
    if !delivered.is_some_and(|row| row["origin"] == "timer" && row["via"] == "start" && row["elapsed_ms"] == deadline)
    {
        return Err("durable timer: expected timer/start at exactly 600 fake seconds".into());
    }
    let evidence = json!({"arm_id":"w_1", "in_seconds":DELAY_SECONDS, "restarts":1, "advance_ms":deadline,
        "starts_before_due":0, "starts_at_due":1, "deliveries":1, "origin":"timer", "via":"start",
        "provider_first_text_matches":true, "prompt_in_trace":false});
    artifacts.event("sim.durable_timer", None, Some(&evidence.to_string()))?;
    artifacts.checks.insert("durable_timer".into(), true);
    Ok(())
}
