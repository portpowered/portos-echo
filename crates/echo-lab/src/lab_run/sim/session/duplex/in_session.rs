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

#[path = "loop_voice.rs"]
mod loop_voice;
pub use loop_voice::VOICE_STOP_ID;
#[path = "loop_text.rs"]
mod loop_text;
pub use loop_text::{TEXT_DEAF_ID, TEXT_START_ID};

pub const ID: &str = echo_lab_core::scenario_ids::WAKE_LOOP_CAPPED;
pub const ALARM_ID: &str = echo_lab_core::scenario_ids::WAKE_LOOP_ALARM;
pub const HANDBACK_ID: &str = echo_lab_core::scenario_ids::WAKE_LOOP_HANDBACK;
const LABEL: &str = "Synthetic loop";
const PROMPT: &str = "Synthetic loop marker.";
const OPENING: &str = "The loop is armed.";
const PERIOD_MS: u64 = 15_000;
// Coarse enough that four 15 s ticks fit the sim's phase ceiling.
const CLOCK_STEP_MS: u64 = 500;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Cap,
    Voice,
    TimerVoice,
    /// A capped GPT-Live loop whose first two ticks delegate (dev.57).
    Handback,
    /// A capped GPT-Live loop armed by a Port OS text start (dev.58); deaf:
    /// the device answers no capture request (dev.59).
    TextStart {
        deaf: bool,
    },
}

impl Outcome {
    fn ticks(self) -> usize {
        match self {
            Self::Cap | Self::Handback | Self::TextStart { .. } => 3,
            Self::Voice => 4,
            Self::TimerVoice => 2,
        }
    }

    fn reason(self) -> &'static str {
        match self {
            Self::Cap | Self::Handback | Self::TextStart { .. } => "cap",
            Self::Voice | Self::TimerVoice => "voice",
        }
    }
}

pub struct LoopJourney<'a> {
    options: &'a Options,
    outcome: Outcome,
    runtime: tokio::runtime::Runtime,
    trace: Option<Trace>,
}

impl<'a> LoopJourney<'a> {
    pub fn new(options: &'a Options, id: &str) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|_| "capped loop: runtime unavailable")?;
        Ok(Self {
            options,
            outcome: match id {
                ALARM_ID => Outcome::Voice,
                HANDBACK_ID => Outcome::Handback,
                VOICE_STOP_ID => Outcome::TimerVoice,
                TEXT_START_ID => Outcome::TextStart { deaf: false },
                TEXT_DEAF_ID => Outcome::TextStart { deaf: true },
                _ => Outcome::Cap,
            },
            runtime,
            trace: None,
        })
    }
}

impl Driver for LoopJourney<'_> {
    fn execute(&mut self, step: &Step, _: usize, _: Option<&Step>, artifacts: &mut Artifacts) -> Result<(), String> {
        match step {
            Step::Press(key) if key == "wake" && self.trace.is_none() => {
                let trace = if self.outcome == Outcome::TimerVoice {
                    self.runtime.block_on(loop_voice::journey(self.options, artifacts))?
                } else if let Outcome::TextStart { deaf } = self.outcome {
                    self.runtime
                        .block_on(loop_text::journey(self.options, deaf, artifacts))?
                } else {
                    self.runtime.block_on(journey(self.options, self.outcome, artifacts))?
                };
                self.trace = Some(trace);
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

async fn journey(options: &Options, outcome: Outcome, artifacts: &mut Artifacts) -> Result<Trace, String> {
    let max_fires = if outcome == Outcome::Voice { 8 } else { outcome.ticks() };
    let mut turns = vec![json!([
        {"call":"start_loop","arguments":{
            "label":LABEL,"every_seconds":PERIOD_MS / 1_000,"prompt":PROMPT,"max_fires":max_fires
        }}, {"say":OPENING}
    ])];
    if outcome == Outcome::Handback {
        // Ticks 1 and 2 delegate. The voice speaks tick 1's answer only when
        // asked again, and never speaks tick 2's.
        turns.push(json!([{"say":"It is noon.","handback":"speak"}]));
        turns.push(json!([{"say":"It is one.","handback":"ignore"}]));
    }
    let fixture = json!({"loop_marker":PROMPT,"realtime_loop":outcome == Outcome::Voice,"turns":turns});
    let mut world = World::start_configured(
        options,
        artifacts.root.join("loop.private"),
        &fixture,
        |root| configure(root, outcome),
        false,
        Some(1_796_626_200),
    )
    .await?;
    let result = tokio::time::timeout(crate::lab_run::sim::RUN_LIVENESS, turn_sequence(&mut world, outcome)).await;
    if !matches!(&result, Ok(Ok(()))) {
        wake::retain_trace(&mut world, artifacts)?;
    }
    let closed = world.close().await;
    result.map_err(|_| "capped loop: turn sequence timed out")??;
    let (snapshot, trace) = closed?;
    wake::save_trace(&trace, &artifacts.root)?;
    artifacts.evidence.push("wake.trace.jsonl".into());
    check_outcome(&snapshot, &trace, outcome, artifacts)?;
    Ok(trace)
}

fn configure(root: &Path, outcome: Outcome) -> Result<(), String> {
    let path = root.join("configured.private/bridge.toml");
    let text = std::fs::read_to_string(&path).map_err(|_| "capped loop: missing fixture config")?;
    let text = text.replace("session_listen_seconds = 15 ", "session_listen_seconds = 3 ");
    let mut text = match outcome {
        Outcome::Cap => text.replace("session_max_seconds = 600 ", "session_max_seconds = 36 "),
        Outcome::Handback => text,
        _ => text.replace("[live]\n", "[live]\nprotocol = \"realtime\"\n"),
    };
    if outcome == Outcome::TimerVoice {
        // A timer's run starts with text: only `remote_mic` lets its ticks ask
        // the device for a run (`wake-loop-text-deaf` covers the Echo's own).
        text.push_str("\n[portos_endpoint]\nremote_mic = true\n");
    }
    std::fs::write(path, text).map_err(|_| "capped loop: cannot configure session windows".into())
}

async fn turn_sequence(world: &mut World, outcome: Outcome) -> Result<(), String> {
    world.satellite.wake().await?;
    world.connected().await?;
    arm_loop(world, "w_1").await?;
    match outcome {
        Outcome::Cap => capped_turns(world).await,
        Outcome::Handback => handback_turns(world).await,
        Outcome::Voice => alarm_turns(world).await,
        Outcome::TimerVoice | Outcome::TextStart { .. } => Err("loop: this journey has no voice wake".into()),
    }
}

async fn arm_loop(world: &mut World, id: &str) -> Result<(), String> {
    world.provider.control(Control::Delegate(0)).await?;
    world
        .wait("loop arm", |world| world.provider.count("models") == 2, 0)
        .await?;
    let output = oracle::decode(&world.provider.observed.borrow()["models"][1]["outputs"][0]);
    if output != Some(json!({"id":id,"label":LABEL,"every":"15 s"})) {
        return Err("capped loop: wrong provider arm result".into());
    }
    Ok(())
}

async fn capped_turns(world: &mut World) -> Result<(), String> {
    play(world, 0, OPENING).await?;
    for index in 1..=Outcome::Cap.ticks() {
        live_tick(world, index, index, CLOCK_STEP_MS).await?;
    }
    settle(world).await
}

async fn handback_turns(world: &mut World) -> Result<(), String> {
    play(world, 0, OPENING).await?;
    // Tick 1's answer plays once the bridge asks for it again.
    live_tick(world, 1, 1, 1_000).await?;
    // Tick 2's answer is lost: the bridge asks once, then gives it up when
    // the tick's response window (about 60 s) lapses, and lets tick 3 in.
    world
        .wait(
            "lost handback asked again",
            |world| world.provider.count("handbacks") == 2,
            1_000,
        )
        .await?;
    live_tick(world, 2, 3, 2_000).await?;
    settle(world).await
}

async fn alarm_turns(world: &mut World) -> Result<(), String> {
    world
        .wait("runner handback", |world| world.count("delegation.resolved") == 1, 20)
        .await?;
    play_realtime(world, 0, OPENING).await?;
    let ticks = Outcome::Voice.ticks();
    for index in 1..=ticks {
        realtime_tick(world, index).await?;
    }
    stop_from_voice(world, "w_1").await?;
    settle(world).await?;
    let observed = world.provider.observed.borrow();
    if !voice_completed(&observed, "w_1") || observed["realtime_inputs"].as_array().map(Vec::len) != Some(ticks) {
        return Err("loop: wrong receipt or unexpected extra realtime tick".into());
    }
    Ok(())
}

/// The voice's `index`th tick response, from tick `tick`, at `step` ms per clock step. Each tick
/// opens one device reply, an empty one too, so the tick's reply is the device's `tick`th.
async fn live_tick(world: &mut World, index: usize, tick: usize, step: u64) -> Result<(), String> {
    // Service both RTC peers between fake clock steps. GPT-Live sends silent
    // RTP while it waits (dev.56); only the tick's response ends it.
    world.provider.silent_rtp(true);
    let replied = world
        .wait(
            "loop reply",
            |world| world.provider.count("wake_responses") == index,
            step,
        )
        .await;
    world.provider.silent_rtp(false);
    replied?;
    let reply = format!("Loop check {tick} completed.");
    if world.provider.observed.borrow()["wake_responses"][index - 1] != reply {
        return Err("capped loop: wrong provider tick response".into());
    }
    play(world, tick, &reply).await
}

async fn realtime_tick(world: &mut World, index: usize) -> Result<(), String> {
    world
        .wait(
            "realtime loop input and speech request",
            |world| {
                world.provider.count("realtime_inputs") == index && world.provider.count("realtime_responses") == index
            },
            CLOCK_STEP_MS,
        )
        .await?;
    let expected = format!("{PROMPT} (tick {index})");
    if !world.provider.observed.borrow()["realtime_inputs"][index - 1]
        .as_str()
        .is_some_and(|text| text.ends_with(&expected))
    {
        return Err(format!("alarm loop: wrong text at tick {index}"));
    }
    play_realtime(world, index, &format!("Loop check {index} completed.")).await
}

async fn settle(world: &mut World) -> Result<(), String> {
    world
        .wait(
            "normal idle settlement",
            |world| world.count("session.ended") == 1,
            CLOCK_STEP_MS,
        )
        .await?;
    let after_stop = world.epoch() + PERIOD_MS;
    world
        .wait(
            "one period after stop",
            |world| world.epoch() >= after_stop,
            CLOCK_STEP_MS,
        )
        .await
}

async fn stop_from_voice(world: &mut World, id: &str) -> Result<(), String> {
    world
        .provider
        .control(Control::Realtime(json!({
            "type":"response.output_item.done",
            "item":{"type":"function_call","name":"stop_loop","call_id":"alarm-stop","arguments":json!({"id":id}).to_string()}
        })))
        .await?;
    world
        .wait(
            "voice stop settlement",
            |world| world.count("loop.stopped") == 1 && world.provider.count("realtime_tool_outputs") == 1,
            0,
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

pub(super) async fn play_realtime(world: &mut World, index: usize, reply: &str) -> Result<(), String> {
    play_realtime_reply(world, index, reply, true).await
}

async fn play_realtime_reply(world: &mut World, index: usize, reply: &str, trace_played: bool) -> Result<(), String> {
    let replies_in_run = world.count("reply.played");
    let id = format!("alarm-reply-{index}");
    world
        .provider
        .control(Control::Realtime(
            json!({"type":"output_audio_buffer.started","response_id":id}),
        ))
        .await?;
    world
        .provider
        .control(Control::Events(
            "alarm-transcript",
            vec![
                json!({"type":"response.created","response":{"id":id}}),
                json!({"type":"response.output_audio_transcript.delta","item_id":id,"delta":reply}),
            ],
        ))
        .await?;
    let base = world.start_pcm(index).await?;
    world.tail_pcm(base).await?;
    world
        .provider
        .control(Control::Realtime(
            json!({"type":"output_audio_buffer.stopped","response_id":id}),
        ))
        .await?;
    world
        .provider
        .control(Control::Events(
            "alarm-transcript-done",
            vec![
                json!({"type":"response.output_audio_transcript.done","item_id":id,"transcript":reply}),
                json!({"type":"response.done","response":{"id":id}}),
            ],
        ))
        .await?;
    world
        .wait(
            "realtime device and bridge Played",
            |world| {
                (!trace_played || world.count("reply.played") == replies_in_run + 1)
                    && world.satellite.observed.borrow().replies_played() == index + 1
            },
            20,
        )
        .await
}

fn check_outcome(snapshot: &Value, trace: &Trace, outcome: Outcome, artifacts: &mut Artifacts) -> Result<(), String> {
    let ticks = outcome.ticks();
    let reason = outcome.reason();
    if snapshot["calls"] != 1
        || (matches!(outcome, Outcome::Cap | Outcome::Handback)
            && (snapshot["wake_items"] != ticks || snapshot["wake_speech_requests"] != ticks))
    {
        return Err(format!(
            "loop: expected {ticks} provider ticks and speech requests in one call"
        ));
    }
    let selectors = json!([
        "loop.started {id: w_1, every_s: 15}",
        format!("wake.delivered {{id: w_1, origin: loop, via: inject, count: {ticks}}}"),
        format!("loop.stopped {{id: w_1, by: {reason}}}"),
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
    if loop_wakes.count() != ticks
        || trace
            .records
            .iter()
            .filter(|row| row["event"] == "loop.stopped")
            .count()
            != 1
    {
        return Err("loop: unexpected extra wake or stop".into());
    }
    let evidence = json!({"id":"w_1","every_seconds":PERIOD_MS / 1_000,"deliveries":ticks,"stopped_by":reason,"session_ended":1,"post_stop_ticks":0});
    let check = match outcome {
        Outcome::Cap => "capped_loop",
        Outcome::Handback => "handback_loop",
        _ => "alarm_loop",
    };
    artifacts.event(&format!("sim.{check}"), None, Some(&evidence.to_string()))?;
    artifacts.checks.insert(check.into(), true);
    Ok(())
}

fn voice_completed(observed: &Value, id: &str) -> bool {
    let results = observed["realtime_tool_outputs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["call_id"] == "alarm-stop")
        .map(|item| oracle::decode(&item["output"]))
        .collect::<Vec<_>>();
    results == [Some(json!({"stopped":[id]}))]
}
