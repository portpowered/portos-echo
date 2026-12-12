//! Spoken stop after two settled replies in a quiet timer-started call.
use super::super::timer;
use super::{
    Artifacts, CLOCK_STEP_MS, Control, LABEL, OPENING, Options, Outcome, PERIOD_MS, PROMPT, Trace, Value, World,
    arm_loop, configure, json, play_realtime_reply, settle, stop_from_voice, voice_completed, wake,
};

pub const VOICE_STOP_ID: &str = echo_lab_core::scenario_ids::WAKE_LOOP_VOICE_STOP;
const ANSWER: &str = "I'm up";
// eSpeak NG en-us at 170 words/minute, resampled to mono 16 kHz PCM16 LE.
const SPOKEN_ANSWER: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/lab/wake-loop-im-up.pcm"
));

pub(super) async fn journey(options: &Options, artifacts: &mut Artifacts) -> Result<Trace, String> {
    let (armed, epoch) = tokio::time::timeout(crate::lab_run::sim::RUN_LIVENESS, timer::arm(options, artifacts))
        .await
        .map_err(|_| "voice stop: timer arm timed out")??;
    let script = json!({"realtime_loop":true,"loop_marker":PROMPT,"turns":[[
        {"call":"start_loop","arguments":{"label":LABEL,"every_seconds":PERIOD_MS / 1_000,"prompt":PROMPT,"max_fires":8}},
        {"say":OPENING}
    ]]});
    let (mut world, _, _) = armed
        .restart(
            options,
            &script,
            |root| {
                timer::utc(root)?;
                configure(root, Outcome::TimerVoice)
            },
            epoch,
        )
        .await?;
    let result = tokio::time::timeout(crate::lab_run::sim::RUN_LIVENESS, sequence(&mut world)).await;
    if !matches!(&result, Ok(Ok(()))) {
        wake::retain_trace(&mut world, artifacts)?;
    }
    let requests = world.satellite.capture_requests();
    let snapshot = world.close().await;
    result.map_err(|_| "voice stop: timer and loop sequence timed out")??;
    let (snapshot, trace) = snapshot?;
    wake::save_trace(&trace, &artifacts.root)?;
    artifacts.evidence.push("wake.trace.jsonl".into());
    verify(&trace, &snapshot, requests, artifacts)?;
    Ok(trace)
}

async fn sequence(world: &mut World) -> Result<(), String> {
    let due = timer::DELAY_SECONDS * 1_000;
    world.step(due - 200).await?;
    if world.count("run.started") != 0 {
        return Err("voice stop: timer started before it was due".into());
    }
    world.step(200).await?;
    world.connected().await?;
    world
        .wait("timer text", |world| world.provider.count("realtime_inputs") == 1, 0)
        .await?;
    if !world.provider.observed.borrow()["realtime_inputs"][0]
        .as_str()
        .is_some_and(|text| text.contains(timer::PROMPT))
    {
        return Err("voice stop: timer prompt did not open the call".into());
    }
    arm_loop(world, "w_2").await?;
    world
        .wait("loop handback", |world| world.count("delegation.resolved") == 1, 20)
        .await?;
    play_realtime_reply(world, 0, OPENING, true).await?;
    if world.satellite.capture_requests() != 0 {
        return Err("voice stop: capture opened before the first tick reply".into());
    }
    for tick in 1..=Outcome::TimerVoice.ticks() {
        world
            .wait(
                "timer loop tick text",
                |world| world.provider.count("realtime_inputs") == tick + 1,
                CLOCK_STEP_MS,
            )
            .await?;
        let expected = format!("{PROMPT} (tick {tick})");
        if !world.provider.observed.borrow()["realtime_inputs"][tick]
            .as_str()
            .is_some_and(|text| text.ends_with(&expected))
        {
            return Err(format!("voice stop: wrong text for tick {tick}"));
        }
        play_realtime_reply(world, tick, &format!("Loop check {tick} completed."), true).await?;
        world
            .wait(
                "matched loop capture",
                |world| world.count("mic.opened") == tick && world.satellite.capture_requests() == tick,
                20,
            )
            .await?;
    }
    spoken_stop(world).await?;
    settle(world).await
}

async fn spoken_stop(world: &mut World) -> Result<(), String> {
    if world.provider.received_media().0 == 0 || speech_packets(world) != 0 {
        return Err("voice stop: expected only paced silence before the answer".into());
    }
    world.satellite.speak_in_capture(SPOKEN_ANSWER).await?;
    world
        .wait(
            "spoken PCM reached the loopback provider",
            |world| speech_packets(world) > 0,
            0,
        )
        .await?;
    world
        .provider
        .control(Control::Realtime(json!({
            "type":"conversation.item.input_audio_transcription.completed",
            "item_id":"alarm-user-answer","content_index":0,"transcript":ANSWER
        })))
        .await?;
    stop_from_voice(world, "w_2").await?;
    if !voice_completed(&world.provider.observed.borrow(), "w_2") {
        return Err("voice stop: wrong tool output".into());
    }
    Ok(())
}

fn speech_packets(world: &World) -> u64 {
    world.provider.observed.borrow()["speech_packets"].as_u64().unwrap_or(0)
}

fn verify(trace: &Trace, snapshot: &Value, requests: usize, artifacts: &mut Artifacts) -> Result<(), String> {
    let rows = &trace.records;
    let opens: Vec<_> = rows.iter().filter(|row| row["event"] == "mic.opened").collect();
    let stops = rows.iter().filter(|row| row["event"] == "loop.stopped").count();
    let ticks = rows
        .iter()
        .filter(|row| row["event"] == "wake.delivered" && row["origin"] == "loop")
        .count();
    let frames = rows
        .iter()
        .find(|row| row["event"] == "wyoming.mic_frames" && row["run_id"] == "run-1")
        .and_then(|row| row["count"].as_u64())
        .unwrap_or(0);
    let chunks = rows
        .iter()
        .find(|row| row["event"] == "mic.completed" && row["run_id"] == "run-1")
        .and_then(|row| row["received_chunks"].as_u64())
        .unwrap_or(0);
    let spoken_uplink = rows.iter().any(|row| {
        row["event"] == "call.uplink"
            && row["phase"] == "run"
            && row["events"]["conversation.item.input_audio_transcription.completed"] == 1
            && row["level"]["peak_dbfs"].as_f64().is_some_and(|peak| peak > -60.0)
    });
    if snapshot["calls"] != 1
        || (ticks, requests, opens.len(), stops) != (2, 2, 2, 1)
        || frames == 0
        || chunks == 0
        || !spoken_uplink
    {
        return Err("voice stop: expected one call, two tick/capture pairs, audible uplink and one stop".into());
    }
    if !opens.iter().all(|row| {
        row["by"] == "loop" && row["run_id"] == "run-1" && row.as_object().is_some_and(|fields| fields.len() == 5)
    }) {
        return Err("voice stop: unexpected loop microphone trace envelope".into());
    }
    let evidence = json!({"origin":"timer","deliveries":ticks,"capture_requests":requests,"mic_opened":opens.len(),
        "stopped_by":"voice","mic_frames":frames,"received_chunks":chunks,"post_stop_ticks":0,"post_stop_capture_requests":0});
    artifacts.event("sim.timer_loop_voice_stop", None, Some(&evidence.to_string()))?;
    artifacts.checks.insert("timer_loop_voice_stop".into(), true);
    Ok(())
}
