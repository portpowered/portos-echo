//! A GPT-Live loop armed by a Port OS text start: no microphone run is open.
//! With `remote_mic`, each tick's reply opens one loop capture (dev.58 on the
//! Echo). Without it, as on the Echo, no tick asks the device for a run: the
//! deaf device here, like the Echo (dev.59 to dev.61), answers no capture
//! request and then plays no reply, so one request would silence every later
//! tick. Each tick is spoken.
use super::{
    Artifacts, CLOCK_STEP_MS, LABEL, OPENING, Options, Outcome, PERIOD_MS, PROMPT, Trace, World, json, live_tick,
    settle, wake,
};
use std::path::Path;

pub const TEXT_START_ID: &str = echo_lab_core::scenario_ids::WAKE_LOOP_TEXT_LIVE;
pub const TEXT_DEAF_ID: &str = echo_lab_core::scenario_ids::WAKE_LOOP_TEXT_DEAF;
const TEXT: &str = "Loop text marker";

pub(super) async fn journey(options: &Options, deaf: bool, artifacts: &mut Artifacts) -> Result<Trace, String> {
    let ticks = Outcome::TextStart { deaf }.ticks();
    let script = json!({"remote_start":{"text":TEXT},"text_loop":true,"loop_marker":PROMPT,"turns":[[
        {"call":"start_loop","arguments":{"label":LABEL,"every_seconds":PERIOD_MS / 1_000,"prompt":PROMPT,"max_fires":ticks}},
        {"say":OPENING}
    ]]});
    let configure: fn(&Path) -> Result<(), String> = if deaf { echo_window } else { short_window };
    let (mut world, mut gateway) = wake::paired_with(options, artifacts, &script, true, configure).await?;
    let result = tokio::time::timeout(crate::lab_run::sim::RUN_LIVENESS, async {
        gateway.send(&script).await?;
        gateway.expect("gateway.remote_sent").await?;
        if deaf {
            world.satellite.ignore_capture_requests();
        }
        sequence(&mut world, deaf).await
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
    verify(&trace, requests, deaf, artifacts)?;
    Ok(trace)
}

/// `remote_mic` and a listen window shorter than the tick period: each
/// tick's listen lapses and parks the run before the next tick.
fn short_window(root: &Path) -> Result<(), String> {
    configure(root, 3, true)
}

/// The Echo's own settings: no `remote_mic`, and an 18 s window, longer than
/// the 15 s tick period, so the next tick enters while the run still listens.
fn echo_window(root: &Path) -> Result<(), String> {
    configure(root, 18, false)
}

fn configure(root: &Path, window: u32, remote_mic: bool) -> Result<(), String> {
    let path = root.join("configured.private/bridge.toml");
    let text = std::fs::read_to_string(&path).map_err(|_| "text loop: missing fixture config")?;
    let text = text
        .replace(
            "session_listen_seconds = 15 ",
            &format!("session_listen_seconds = {window} "),
        )
        .replace("remote_mic=true", &format!("remote_mic={remote_mic}"));
    std::fs::write(path, text).map_err(|_| "text loop: cannot configure session windows".into())
}

async fn sequence(world: &mut World, deaf: bool) -> Result<(), String> {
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
    let ticks = Outcome::TextStart { deaf }.ticks();
    for tick in 1..=ticks {
        live_tick(world, tick + 1, tick, CLOCK_STEP_MS).await?;
        // The final tick retires the loop: it opens no capture.
        // A deaf run's requests are counted at the end (`verify`): one sent
        // here silences the next tick, as on the Echo.
        let after = tick.min(ticks - 1);
        let (opened, skipped) = if deaf { (0, after) } else { (after, 0) };
        heard_while(world, |world| {
            world.count("mic.opened") == opened
                && world.count("mic.loop_skipped") == skipped
                && (deaf || world.satellite.capture_requests() == after)
        })
        .await?;
    }
    settle(world).await
}

/// Step until the tick's loop capture settles. All the while the call hears
/// input: GPT-Live is clocked by it, and after the 2 s hole the Echo left
/// here it answered no later tick (dev.59).
async fn heard_while(world: &mut World, done: impl Fn(&World) -> bool) -> Result<(), String> {
    const QUIET_MS: u64 = 500;
    let expires = tokio::time::Instant::now() + crate::lab_run::sim::STAGE_LIVENESS;
    let (mut heard, mut quiet) = (world.provider.received_media().0, 0);
    while !done(world) {
        if tokio::time::Instant::now() >= expires {
            return Err("text loop: loop capture after a Live tick stalled".into());
        }
        world
            .provider
            .tick()
            .await
            .map_err(|error| format!("text loop: {error}"))?;
        world.step(20).await?;
        let now = world.provider.received_media().0;
        quiet = if now == heard { quiet + 20 } else { 0 };
        heard = now;
        if quiet >= QUIET_MS {
            return Err("text loop: the call heard no input while the device's run was awaited".into());
        }
    }
    Ok(())
}

fn verify(trace: &Trace, requests: usize, deaf: bool, artifacts: &mut Artifacts) -> Result<(), String> {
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
    let skips = rows
        .iter()
        .filter(|row| row["event"] == "mic.loop_skipped" && row["reason"] == "no_device_run")
        .count();
    let expected = Outcome::TextStart { deaf }.ticks();
    let (opened, asked, skipped) = if deaf {
        (0, 0, expected - 1)
    } else {
        (expected - 1, expected - 1, 0)
    };
    if (
        ticks,
        opens,
        requests,
        skips,
        count("loop.stopped"),
        count("reply.played"),
    ) != (expected, opened, asked, skipped, 1, expected + 1)
    {
        return Err(format!(
            "text loop: expected {expected} spoken ticks, after each but the last a capture or a skip, and one stop"
        ));
    }
    let evidence = json!({"origin":"portos","deliveries":ticks,"mic_opened":opens,"capture_requests":requests,
        "replies_played":expected + 1,"stopped_by":"cap","deaf":deaf});
    artifacts.event("sim.text_loop_live", None, Some(&evidence.to_string()))?;
    artifacts
        .checks
        .insert(if deaf { "text_loop_deaf" } else { "text_loop_live" }.into(), true);
    Ok(())
}
