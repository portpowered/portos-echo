//! Drive a bounded loop through the real bridge and the loopback voice provider.
use super::{duplex::World, oracle, provider::Control, wake};
use crate::lab_run::{
    Driver, Step,
    run_options::Options,
    run_report::Artifacts,
    sim::{selectors, trace::Trace},
};
use serde_json::{Value, json};
use std::path::Path;

pub const ID: &str = "wake-loop-capped";
const LABEL: &str = "Synthetic loop";
const PROMPT: &str = "Synthetic loop marker.";
const OPENING: &str = "The loop is armed.";
const PERIOD_MS: u64 = 5_000;
const CLOCK_STEP_MS: u64 = 100;
const TICKS: usize = 3;

pub struct CappedLoop<'a> {
    options: &'a Options,
    runtime: tokio::runtime::Runtime,
    trace: Option<Trace>,
}

impl<'a> CappedLoop<'a> {
    pub fn new(options: &'a Options) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|_| "capped loop: runtime unavailable")?;
        Ok(Self {
            options,
            runtime,
            trace: None,
        })
    }
}

impl Driver for CappedLoop<'_> {
    fn execute(&mut self, step: &Step, _: usize, _: Option<&Step>, artifacts: &mut Artifacts) -> Result<(), String> {
        match step {
            Step::Press(key) if key == "wake" && self.trace.is_none() => {
                self.trace = Some(self.runtime.block_on(journey(self.options, artifacts))?);
                Ok(())
            }
            Step::Trace(values) => {
                let trace = self.trace.as_ref().ok_or("capped loop: missing completed run")?;
                selectors::check(&trace.records, &selectors::parse(values)?, Some("run-1"))
            }
            _ => Err("capped loop: expected wake followed by trace checks".into()),
        }
    }

    fn close(&mut self, _: &mut Artifacts) -> Result<(), String> {
        // Each journey closes its bridge, provider, and satellite before returning.
        Ok(())
    }
}

async fn journey(options: &Options, artifacts: &mut Artifacts) -> Result<Trace, String> {
    let fixture = json!({"loop_marker":PROMPT,"turns":[[
        {"call":"start_loop","arguments":{
            "label":LABEL,"every_seconds":PERIOD_MS / 1_000,"prompt":PROMPT,"max_fires":TICKS
        }}, {"say":OPENING}
    ]]});
    let mut world = World::start_configured(
        options,
        artifacts.root.join("loop.private"),
        &fixture,
        configure,
        false,
        Some(1_796_626_200),
    )
    .await?;
    let result = tokio::time::timeout(wake::PHASE_CEILING, turn_sequence(&mut world)).await;
    if !matches!(&result, Ok(Ok(()))) {
        wake::retain_trace(&mut world, artifacts)?;
    }
    let closed = world.close().await;
    result.map_err(|_| "capped loop: turn sequence timed out")??;
    let (snapshot, trace) = closed?;
    wake::save_trace(&trace, &artifacts.root)?;
    artifacts.evidence.push("wake.trace.jsonl".into());
    check_outcome(&snapshot, &trace, artifacts)?;
    Ok(trace)
}

fn configure(root: &Path) -> Result<(), String> {
    let path = root.join("configured.private/bridge.toml");
    let text = std::fs::read_to_string(&path).map_err(|_| "capped loop: missing fixture config")?;
    let text = text
        .replace("session_listen_seconds = 15 ", "session_listen_seconds = 3 ")
        .replace("session_max_seconds = 600 ", "session_max_seconds = 12 ");
    std::fs::write(path, text).map_err(|_| "capped loop: cannot configure session windows".into())
}

async fn turn_sequence(world: &mut World) -> Result<(), String> {
    world.satellite.wake().await?;
    world.connected().await?;
    world.provider.control(Control::Delegate(0)).await?;
    world
        .wait("loop arm", |world| world.provider.count("models") == 2, 0)
        .await?;
    let output = oracle::decode(&world.provider.observed.borrow()["models"][1]["outputs"][0]);
    if output != Some(json!({"id":"w_1","label":LABEL,"every":"5 s"})) {
        return Err("capped loop: wrong provider arm result".into());
    }
    play(world, 0, OPENING).await?;
    for index in 1..=TICKS {
        // Service both RTC peers between fake clock steps so the idle gap
        // exercises the live run while its transport is still connected.
        world
            .wait(
                "loop reply",
                |world| world.provider.count("wake_responses") == index,
                CLOCK_STEP_MS,
            )
            .await?;
        let reply = format!("Loop check {index} completed.");
        if world.provider.observed.borrow()["wake_responses"][index - 1] != reply {
            return Err("capped loop: wrong provider tick response".into());
        }
        play(world, index, &reply).await?;
    }
    world
        .wait(
            "normal idle settlement",
            |world| world.count("session.ended") == 1,
            CLOCK_STEP_MS,
        )
        .await?;
    let after_cap = world.epoch() + PERIOD_MS;
    world
        .wait(
            "one period after cap",
            |world| world.epoch() >= after_cap,
            CLOCK_STEP_MS,
        )
        .await
}

async fn play(world: &mut World, index: usize, reply: &str) -> Result<(), String> {
    if index == 0 {
        world
            .wait("runner handback", |world| world.provider.count("appends") == 1, 20)
            .await?;
        world.transcript("loop-armed", "assistant", reply, false).await?;
    }
    let base = world.start_pcm(index).await?;
    world.tail_pcm(base).await?;
    world.played(index, reply).await
}

fn check_outcome(snapshot: &Value, trace: &Trace, artifacts: &mut Artifacts) -> Result<(), String> {
    if snapshot["calls"] != 1 || snapshot["wake_items"] != TICKS || snapshot["wake_speech_requests"] != TICKS {
        return Err("capped loop: expected three provider ticks and speech requests in one call".into());
    }
    let selectors = json!([
        "loop.started {id: w_1, every_s: 5}",
        "wake.delivered {id: w_1, origin: loop, via: inject, count: 3}",
        "loop.stopped {id: w_1, by: cap}",
        "session.ended"
    ]);
    selectors::check(
        &trace.records,
        &selectors::parse(selectors.as_array().ok_or("invalid loop oracle")?)?,
        Some("run-1"),
    )?;
    let loop_wakes = trace
        .records
        .iter()
        .filter(|row| row["event"] == "wake.delivered" && row["origin"] == "loop");
    if loop_wakes.count() != TICKS {
        return Err("capped loop: unexpected extra loop wake".into());
    }
    let evidence = json!({"id":"w_1","every_seconds":5,"deliveries":TICKS,"stopped_by":"cap","session_ended":1,"post_cap_ticks":0});
    artifacts.event("sim.capped_loop", None, Some(&evidence.to_string()))?;
    artifacts.checks.insert("capped_loop".into(), true);
    Ok(())
}
