//! A GPT-Live loop armed by a Port OS text start: no microphone run is open,
//! so each tick's reply must open one loop capture (dev.58 on the Echo).
use super::{
    Artifacts, CLOCK_STEP_MS, LABEL, OPENING, Options, Outcome, PERIOD_MS, PROMPT, Trace, World, json, live_tick,
    settle, wake,
};
use std::path::Path;

pub const TEXT_START_ID: &str = echo_lab_core::scenario_ids::WAKE_LOOP_TEXT_LIVE;
const TEXT: &str = "Loop text marker";

pub(super) async fn journey(options: &Options, artifacts: &mut Artifacts) -> Result<Trace, String> {
    let ticks = Outcome::TextStart.ticks();
    let script = json!({"remote_start":{"text":TEXT},"text_loop":true,"loop_marker":PROMPT,"turns":[[
        {"call":"start_loop","arguments":{"label":LABEL,"every_seconds":PERIOD_MS / 1_000,"prompt":PROMPT,"max_fires":ticks}},
        {"say":OPENING}
    ]]});
    let (mut world, mut gateway) = wake::paired_with(options, artifacts, &script, true, configure).await?;
    let result = tokio::time::timeout(crate::lab_run::sim::RUN_LIVENESS, async {
        gateway.send(&script).await?;
        gateway.expect("gateway.remote_sent").await?;
        sequence(&mut world).await
    })
    .await;
    if !matches!(&result, Ok(Ok(()))) {
        wake::retain_trace(&mut world, artifacts)?;
    }
    let requests = world.satellite.capture_requests();
    let closed = world.close().await;
    let disconnected = gateway.close().await;
    result.map_err(|_| "text loop: start and loop sequence timed out")??;
    let (_, trace) = closed?;
    disconnected?;
    wake::save_trace(&trace, &artifacts.root)?;
    artifacts.evidence.push("wake.trace.jsonl".into());
    verify(&trace, requests, artifacts)?;
    Ok(trace)
}

/// The Echo's own settings: no `remote_mic`, a short listen window.
fn configure(root: &Path) -> Result<(), String> {
    let path = root.join("configured.private/bridge.toml");
    let text = std::fs::read_to_string(&path).map_err(|_| "text loop: missing fixture config")?;
    let text = text
        .replace("session_listen_seconds = 15 ", "session_listen_seconds = 3 ")
        .replace("remote_mic=true", "remote_mic=false");
    std::fs::write(path, text).map_err(|_| "text loop: cannot configure session windows".into())
}

async fn sequence(world: &mut World) -> Result<(), String> {
    world
        .wait("text start arms the loop", |world| world.count("loop.started") == 1, 20)
        .await?;
    world
        .wait(
            "spoken opening answer",
            |world| world.provider.count("wake_responses") == 1 && world.provider.media_ready(),
            20,
        )
        .await?;
    let pcm = world.start_pcm(0).await?;
    world.tail_pcm(pcm).await?;
    world.played(0, OPENING).await?;
    if world.satellite.capture_requests() != 0 {
        return Err("text loop: capture opened before the first tick".into());
    }
    let ticks = Outcome::TextStart.ticks();
    for tick in 1..=ticks {
        live_tick(world, tick + 1, tick, CLOCK_STEP_MS).await?;
        // The final tick retires the loop: it opens no capture.
        let opened = tick.min(ticks - 1);
        world
            .wait(
                "loop capture after a Live tick",
                |world| world.count("mic.opened") == opened && world.satellite.capture_requests() == opened,
                20,
            )
            .await?;
    }
    settle(world).await
}

fn verify(trace: &Trace, requests: usize, artifacts: &mut Artifacts) -> Result<(), String> {
    let rows = &trace.records;
    let count = |event: &str| rows.iter().filter(|row| row["event"] == event).count();
    let ticks = rows
        .iter()
        .filter(|row| row["event"] == "wake.delivered" && row["origin"] == "loop")
        .count();
    let opens = rows
        .iter()
        .filter(|row| row["event"] == "mic.opened" && row["by"] == "loop")
        .count();
    let expected = Outcome::TextStart.ticks();
    if (ticks, opens, requests, count("loop.stopped"), count("reply.played"))
        != (expected, expected - 1, expected - 1, 1, expected + 1)
    {
        return Err(format!(
            "text loop: expected {expected} spoken ticks, a loop capture after each but the last, and one stop"
        ));
    }
    let evidence = json!({"origin":"portos","deliveries":ticks,"mic_opened":opens,"capture_requests":requests,
        "replies_played":expected + 1,"stopped_by":"cap"});
    artifacts.event("sim.text_loop_live", None, Some(&evidence.to_string()))?;
    artifacts.checks.insert("text_loop_live".into(), true);
    Ok(())
}
