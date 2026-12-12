//! Follow a remote wake through the paired gateway, one call and two replies.
use super::{duplex::World, provider::Control, wake};
use crate::lab_run::{
    Driver, EndpointAction, Step,
    run_options::Options,
    run_oracles,
    run_report::Artifacts,
    sim::{admission, process::Process, selectors, trace::Trace},
};
use serde_json::{Value, json};
use tokio::time::timeout;

pub const ID: &str = echo_lab_core::scenario_ids::WAKE_REMOTE_LIVE;
pub const QUESTION: &str = "What time is it?";
const FIRST_REPLY: &str = "It is noon.";
/// The reply audio GPT-Live sent after `turn.done` on the Echo (dev.55).
const TAIL_MS: u64 = 600;

pub struct RemoteLive<'a> {
    options: &'a Options,
    runtime: tokio::runtime::Runtime,
    live: Option<(World, Process)>,
    outcome: Option<(Trace, String)>,
}

impl<'a> RemoteLive<'a> {
    pub fn new(options: &'a Options) -> Result<Self, String> {
        if options.scenarios.len() != 1 {
            return Err("live wake: expected one paired endpoint scenario".into());
        }
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|_| "live wake: runtime unavailable")?;
        Ok(Self {
            options,
            runtime,
            live: None,
            outcome: None,
        })
    }
}

impl Driver for RemoteLive<'_> {
    fn execute(&mut self, step: &Step, _: usize, _: Option<&Step>, artifacts: &mut Artifacts) -> Result<(), String> {
        let result = self.runtime.block_on(async {
            timeout(
                wake::PHASE_CEILING,
                execute(self.options, &mut self.live, &mut self.outcome, step, artifacts),
            )
            .await
        });
        result.map_err(|_| "live wake: scenario step timed out")?
    }

    fn close(&mut self, artifacts: &mut Artifacts) -> Result<(), String> {
        if let Some((mut world, mut gateway)) = self.live.take() {
            self.runtime.block_on(async {
                let trace = wake::retain_trace(&mut world, artifacts);
                let closed = world.close().await;
                let disconnected = gateway.close().await;
                trace.and(closed.map(|_| ())).and(disconnected)
            })?;
        }
        Ok(())
    }
}

async fn execute(
    options: &Options,
    live: &mut Option<(World, Process)>,
    outcome: &mut Option<(Trace, String)>,
    step: &Step,
    artifacts: &mut Artifacts,
) -> Result<(), String> {
    match step {
        Step::Press(key) if key == "wake" && live.is_none() && outcome.is_none() => {
            let pair = wake::paired(options, artifacts, &script(), false).await?;
            let (world, _) = live.insert(pair);
            world.satellite.wake().await?;
            world
                .wait(
                    "live run",
                    |world| world.count("run.started") == 1 && world.provider.media_ready(),
                    20,
                )
                .await
        }
        Step::SayText(text) if text == QUESTION => {
            let (world, _) = live.as_mut().ok_or("live wake: speech needs its open run")?;
            event(
                world,
                "speech-started",
                json!({"type":"input_audio_buffer.speech_started"}),
            )
            .await?;
            world.satellite.speak(false).await?;
            world.transcript("user-speaking", "user", text, false).await
        }
        Step::Endpoint(EndpointAction::Start) => {
            let (world, gateway) = live.as_mut().ok_or("live wake: command needs its open run")?;
            play_before_wake(world, gateway).await?;
            let transcript = play_wake_reply(world).await?;
            let (world, gateway) = live.take().ok_or("live wake: fixture ended")?;
            *outcome = Some(finish(world, gateway, transcript, artifacts).await?);
            Ok(())
        }
        Step::Trace(values) => {
            let (trace, _) = outcome.as_ref().ok_or("live wake: missing completed trace")?;
            selectors::check(&trace.records, &selectors::parse(values)?, Some("run-1"))
        }
        Step::Speech(phrases) => {
            let (_, text) = outcome.as_ref().ok_or("live wake: missing reply")?;
            run_oracles::speech(text.as_bytes(), phrases)
        }
        _ => Err("live wake: expected wake, speech, endpoint start, then checks".into()),
    }
}

fn script() -> Value {
    json!({"live":true,"remote_start":{"text":wake::TEXT,"context":{"kind":wake::CONTEXT}}})
}

async fn event(world: &mut World, tag: &'static str, event: Value) -> Result<(), String> {
    let sent = world.provider.count("events_sent");
    world.provider.control(Control::Events(tag, vec![event])).await?;
    world
        .wait(tag, |world| world.provider.count("events_sent") > sent, 0)
        .await
}

async fn play_before_wake(world: &mut World, gateway: &mut Process) -> Result<(), String> {
    gateway.send(&script()).await?;
    gateway.expect("gateway.remote_sent").await?;
    world
        .wait(
            "received wake during speech",
            |world| world.count("wake.received") == 1,
            20,
        )
        .await?;
    expect_items(world, 0).await?;
    event(
        world,
        "speech-stopped",
        json!({"type":"input_audio_buffer.speech_stopped"}),
    )
    .await?;
    world.transcript("first-reply", "assistant", FIRST_REPLY, false).await?;
    let pcm = world.start_pcm(0).await?;
    expect_items(world, 0).await?;
    world.tail_pcm(pcm).await?;
    played_with_tail(world).await
}

/// The first reply settles while about 600 ms of its audio still streams
/// after `turn.done`; the provider takes no speech request until that tail
/// ends. A wake delivered at the local boundary goes unanswered (bug 1).
async fn played_with_tail(world: &mut World) -> Result<(), String> {
    world.provider.control(Control::Tail(true)).await?;
    world
        .wait("tail open", |world| world.provider.count("tails") == 1, 0)
        .await?;
    world.transcript("reply-done", "assistant", FIRST_REPLY, true).await?;
    // 30 frames of 20 ms, from the fixture's 11 tone payloads.
    for frames in [0..11, 0..11, 0..8] {
        world.provider.control(Control::Audio(frames)).await?;
    }
    // Fake time only, so a slow host changes nothing: step to the bridge's
    // local boundary (the tail's late frames then play as a reply of their
    // own), take the device's Played with the clock held, then step to the
    // tail's end. The provider must have been asked nothing meanwhile: the
    // bug sent the wake into the tail.
    let sent = world.epoch();
    while world.count("reply.played") == 0 {
        if world.epoch() >= sent + 5_000 {
            return Err("live wake: no reply boundary after the tail".into());
        }
        world.provider.tick().await?;
        world.step(20).await?;
    }
    world
        .wait(
            "device Played",
            |world| world.satellite.observed.borrow().replies_played() != 0,
            0,
        )
        .await?;
    while world.epoch() < sent + TAIL_MS {
        world.provider.tick().await?;
        world.step(20).await?;
    }
    if world.provider.count("wakes_ignored") != 0 {
        return Err("live wake: the wake went out while the reply's audio still streamed".into());
    }
    world.provider.control(Control::Tail(false)).await?;
    world
        .wait("tail closed", |world| world.provider.count("tails") == 2, 0)
        .await
}

async fn play_wake_reply(world: &mut World) -> Result<String, String> {
    world
        .wait(
            "one speakable wake response",
            |world| world.provider.count("wake_responses") == 1,
            20,
        )
        .await?;
    let transcript = world.provider.observed.borrow()["wake_responses"][0]
        .as_str()
        .ok_or("live wake: missing provider transcript")?
        .to_owned();
    let pcm = world.start_pcm(1).await?;
    world.tail_pcm(pcm).await?;
    world.played(1, &transcript).await?;
    expect_items(world, 1).await?;
    world
        .wait(
            "one completed run",
            |world| world.count("bridge.run_completed") == 1,
            500,
        )
        .await?;
    Ok(transcript)
}

async fn expect_items(world: &mut World, count: usize) -> Result<(), String> {
    let checked = world.provider.count("wake_item_checks");
    world.provider.control(Control::ExpectItems(count)).await?;
    world
        .wait(
            "provider wake item count",
            |world| world.provider.count("wake_item_checks") == checked + 1,
            0,
        )
        .await
}

async fn finish(
    world: World,
    mut gateway: Process,
    transcript: String,
    artifacts: &mut Artifacts,
) -> Result<(Trace, String), String> {
    gateway.send(&json!({"action":"wake_ended"})).await?;
    let outcome = gateway.expect("gateway.wake_ended").await?;
    let reply = &admission::replies(&outcome, 1)?[0];
    let payload = admission::answer(reply, "start-session", "LISTENING")?;
    let ended = outcome["ended"]
        .as_array()
        .ok_or("live wake: missing terminal report")?;
    let session = &payload["sessionId"];
    if payload["delivery"] != "DELIVERED"
        || session.as_str().is_none_or(str::is_empty)
        || ended.len() != 1
        || ended[0]["payload"]["sessionId"] != *session
        || ended[0]["payload"]["origin"] != "WAKE"
        || ended[0]["payload"]["reason"] != "COMPLETED"
    {
        return Err("live wake: expected DELIVERED on the same WAKE session with one COMPLETED report".into());
    }
    let wire = world.satellite.observed.borrow().session_observation();
    let (provider, trace) = world.close().await?;
    gateway.close().await?;
    wake::save_trace(&trace, &artifacts.root)?;
    artifacts.evidence.push("wake.trace.jsonl".into());
    verify(&provider, &trace, &wire, &transcript)?;
    let proof = json!({"delivery":"DELIVERED","state":"LISTENING","same_session":true,
        "run_id":"run-1","starts":1,"wake_items_before_played":0,"provider_wake_items":1,
        "speakable_requests":1,"reply_played":2,"reply_cut":0,"reply_text_matched":true,
        "exact_provider_context":true});
    artifacts.event("sim.remote_live_wake", None, Some(&proof.to_string()))?;
    artifacts.checks.insert("remote_live_wake".into(), true);
    Ok((trace, transcript))
}

fn verify(provider: &Value, trace: &Trace, wire: &Value, transcript: &str) -> Result<(), String> {
    let events: Vec<_> = trace
        .records
        .iter()
        .filter_map(|row| {
            let name = row["event"].as_str()?;
            matches!(name, "run.started" | "wake.delivered" | "reply.played" | "reply.cut").then_some((
                name,
                row["run_id"].as_str(),
                row["outcome"].as_str(),
            ))
        })
        .collect();
    if events
        != [
            ("run.started", Some("run-1"), None),
            ("reply.played", Some("run-1"), Some("played")),
            ("wake.delivered", Some("run-1"), None),
            ("reply.played", Some("run-1"), Some("played")),
        ]
    {
        return Err(format!("live wake: wrong run, delivery or playback order {events:?}"));
    }
    let streams = wire["streams"]
        .as_array()
        .ok_or("live wake: missing playback observation")?;
    if streams.len() != 2 || !streams.iter().all(wake::audible_played) {
        return Err("live wake: expected exactly two audible PCM plays with Played receipts".into());
    }
    if provider["calls"] != 1
        || provider["sidebands"] != 1
        || provider["external"] != 0
        || provider["wake_items"] != 1
        || provider["wake_speech_requests"] != 1
        || provider["wake_speech_ignored"].as_u64().unwrap_or(0) != 0
    {
        return Err("live wake: expected one local call, one exact context item and one speakable request".into());
    }
    wake::verify_reply_and_trace("live wake", transcript, trace)
}
