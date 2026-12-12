//! A paired text wake through the prebuilt bridge, pinned Codex and Wyoming.
use super::{duplex::World, provider::Control};
use crate::lab_run::{
    Driver, EndpointAction, Step,
    run_options::Options,
    run_oracles,
    run_report::Artifacts,
    sim::{
        RUN_LIVENESS, STAGE_LIVENESS, admission, controlled, m2::codex::config::Root, process::Process, selectors,
        trace::Trace,
    },
};
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path};
use tokio::time::{Instant, timeout};

pub const ID: &str = echo_lab_core::scenario_ids::WAKE_REMOTE_IDLE;
pub(super) const TEXT: &str = "Wake marker";
pub(super) const CONTEXT: &str = "context-only-fixture";
const REPLY: &str = "Wake marker received.";

pub struct RemoteWake<'a> {
    options: &'a Options,
    runtime: tokio::runtime::Runtime,
    deadline: Instant,
    outcome: Option<Outcome>,
}

struct Outcome {
    trace: Trace,
    transcript: String,
}

impl<'a> RemoteWake<'a> {
    pub fn new(options: &'a Options) -> Result<Self, String> {
        if options.scenarios.len() != 1 {
            return Err("wake: expected one paired endpoint scenario".into());
        }
        Ok(Self {
            options,
            runtime: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .map_err(|_| "wake: runtime unavailable")?,
            deadline: Instant::now() + RUN_LIVENESS,
            outcome: None,
        })
    }
}

impl Driver for RemoteWake<'_> {
    fn execute(&mut self, step: &Step, _: usize, _: Option<&Step>, artifacts: &mut Artifacts) -> Result<(), String> {
        match (step, &self.outcome) {
            (Step::Endpoint(EndpointAction::Start), None) => {
                self.outcome = Some(self.runtime.block_on(controlled(
                    journey(self.options, artifacts),
                    self.options.cancel.as_deref(),
                    self.deadline,
                ))?);
                Ok(())
            }
            (Step::Trace(values), Some(outcome)) => {
                selectors::check(&outcome.trace.records, &selectors::parse(values)?, Some("run-1"))
            }
            (Step::Speech(phrases), Some(outcome)) => run_oracles::speech(outcome.transcript.as_bytes(), phrases),
            _ => Err("wake: expected one text start followed by trace and speech checks".into()),
        }
    }

    fn close(&mut self, _: &mut Artifacts) -> Result<(), String> {
        Ok(())
    }
}

async fn journey(options: &Options, artifacts: &mut Artifacts) -> Result<Outcome, String> {
    let script = json!({"remote_start":{"text":TEXT,"context":{"kind":CONTEXT}}});
    let (mut world, mut gateway) = paired(options, artifacts, &script, true).await?;
    let outcome = run_wake(&mut world, &mut gateway, &script).await;
    let frames = world.satellite.observed.borrow().session_observation();
    if outcome.is_err() {
        retain_trace(&mut world, artifacts)?;
    }
    let closed = world.close().await;
    let disconnected = gateway.close().await;
    let (transcript, session) = outcome?;
    let (snapshot, trace) = closed?;
    disconnected?;
    save_trace(&trace, &artifacts.root)?;
    artifacts.evidence.push("wake.trace.jsonl".into());
    verify(&snapshot, &trace, &frames, &transcript, &session, artifacts)?;
    Ok(Outcome { trace, transcript })
}

pub(super) async fn paired(
    options: &Options,
    artifacts: &Artifacts,
    script: &Value,
    idle_audio: bool,
) -> Result<(World, Process), String> {
    paired_with(options, artifacts, script, idle_audio, |_| Ok(())).await
}

/// A paired run whose bridge config `extra` edits after pairing.
pub(super) async fn paired_with(
    options: &Options,
    artifacts: &Artifacts,
    script: &Value,
    idle_audio: bool,
    extra: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(World, Process), String> {
    let root = Root::new()?;
    let (mut gateway, ready) = admission::open_peer(&options.python, &root.0).await?;
    let origin = ready["origin"].as_str().ok_or("wake: missing endpoint issuer")?;
    let mut world = World::start_configured(
        options,
        artifacts.root.join("wake.private"),
        script,
        |bridge| {
            fs::copy(root.0.join("endpoint.crt"), bridge.join("endpoint.crt"))
                .map_err(|_| "wake: cannot copy the fixture CA")?;
            admission::configure(bridge, origin)?;
            extra(bridge)
        },
        idle_audio,
        Some(admission::EPOCH),
    )
    .await?;
    world.step(500).await?;
    gateway.send(&json!({"action":"ready"})).await?;
    timeout(STAGE_LIVENESS, gateway.expect("gateway.ready"))
        .await
        .map_err(|_| "wake: paired gateway readiness deadline")??;
    Ok((world, gateway))
}

pub(super) fn retain_trace(world: &mut World, artifacts: &mut Artifacts) -> Result<(), String> {
    world.refresh_trace()?;
    save_trace(&world.trace, &artifacts.root)?;
    artifacts.evidence.push("wake.trace.jsonl".into());
    Ok(())
}

async fn run_wake(world: &mut World, gateway: &mut Process, script: &Value) -> Result<(String, String), String> {
    gateway.send(script).await?;
    timeout(STAGE_LIVENESS, gateway.expect("gateway.remote_sent"))
        .await
        .map_err(|_| "wake: remote start send deadline")??;
    let transcript = timeout(STAGE_LIVENESS, playback(world))
        .await
        .map_err(|_| "wake: provider or playback deadline")??;
    let session = timeout(STAGE_LIVENESS, gateway_outcome(gateway))
        .await
        .map_err(|_| "wake: paired gateway reply deadline")??;
    Ok((transcript, session))
}

pub(super) async fn playback(world: &mut World) -> Result<String, String> {
    world
        .wait(
            "opening wake response",
            |world| world.provider.count("wake_responses") == 1,
            0,
        )
        .await?;
    let transcript = world.provider.observed.borrow()["wake_responses"][0]
        .as_str()
        .ok_or("wake: missing provider transcript")?
        .to_owned();
    world
        .wait("provider media readiness", |world| world.provider.media_ready(), 20)
        .await?;
    let pcm = world.start_pcm(0).await?;
    world.tail_pcm(pcm).await?;
    world.played(0, &transcript).await?;
    world.provider.control(Control::ExpectItems(1)).await?;
    world
        .wait(
            "one provider wake item",
            |world| world.provider.count("wake_item_checks") == 1,
            0,
        )
        .await?;
    world
        .wait(
            "completed text-only run",
            |world| world.count("bridge.run_completed") == 1,
            20,
        )
        .await?;
    Ok(transcript)
}

async fn gateway_outcome(gateway: &mut Process) -> Result<String, String> {
    gateway.send(&json!({"action":"wake_ended"})).await?;
    let outcome = gateway.expect("gateway.wake_ended").await?;
    let reply = &admission::replies(&outcome, 1)?[0];
    let payload = admission::answer(reply, "start-session", "THINKING")?;
    let session = payload["sessionId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("wake: missing session ID")?;
    let ended = outcome["ended"]
        .as_array()
        .ok_or("wake: missing session-ended report")?;
    if payload["delivery"] != "STARTED"
        || ended.len() != 1
        || ended[0]["payload"]["sessionId"] != session
        || ended[0]["payload"]["origin"] != "REMOTE"
        || ended[0]["payload"]["reason"] != "COMPLETED"
    {
        return Err("wake: expected STARTED/THINKING and a matching REMOTE/COMPLETED".into());
    }
    Ok(session.to_owned())
}

pub(super) fn save_trace(trace: &Trace, root: &Path) -> Result<(), String> {
    let mut file = fs::File::create(root.join("wake.trace.jsonl")).map_err(|_| "wake: cannot retain trace")?;
    for row in &trace.records {
        writeln!(file, "{row}").map_err(|_| "wake: cannot write trace")?;
    }
    Ok(())
}

fn verify(
    snapshot: &Value,
    trace: &Trace,
    wire: &Value,
    transcript: &str,
    session: &str,
    artifacts: &mut Artifacts,
) -> Result<(), String> {
    let streams = wire["streams"].as_array().ok_or("wake: missing Wyoming streams")?;
    let [stream] = streams.as_slice() else {
        return Err("wake: expected one Wyoming playback stream".into());
    };
    if !audible_played(stream) {
        return Err("wake: expected audible PCM and one Played acknowledgement".into());
    }
    if wire["run_opened_us"] != json!([]) {
        return Err("wake: the text-only start opened microphone capture".into());
    }
    if snapshot["calls"] != 1
        || snapshot["sidebands"] != 1
        || snapshot["external"] != 0
        || snapshot["wake_items"] != 1
        || snapshot["wake_agent_inputs"] != 1
    {
        return Err("wake: expected one local call, one formatted agent input and one Live wake item".into());
    }
    verify_reply_and_trace("wake", transcript, trace)?;
    let evidence = json!({"delivery":"STARTED", "state":"THINKING",
        "session_id":session,"run_id":"run-1","starts":1,"provider_wake_items":1,"agent_inputs":1,
        "reply_played":1,"reply_text_matched":true,"audible_samples":stream["audible_samples"],
        "exact_provider_context":true,"context_in_transcript_or_trace":false});
    artifacts.event("sim.remote_wake", None, Some(&evidence.to_string()))?;
    artifacts.checks.insert("remote_wake".into(), true);
    Ok(())
}

pub(super) fn audible_played(stream: &Value) -> bool {
    let audible_samples = stream["audible_samples"].as_u64();
    stream["ending"] == "stop"
        && stream["played_us"].as_u64().is_some()
        && audible_samples.is_some_and(|samples| samples >= 2_400)
}

pub(super) fn verify_reply_and_trace(phase: &str, transcript: &str, trace: &Trace) -> Result<(), String> {
    if transcript != REPLY {
        return Err(format!("{phase}: recorded reply did not match"));
    }
    let mut rows = trace.records.iter().map(Value::to_string);
    if rows.any(|row| row.contains(CONTEXT) || row.contains(TEXT)) {
        return Err(format!("{phase}: fixture input leaked into the trace"));
    }
    Ok(())
}
