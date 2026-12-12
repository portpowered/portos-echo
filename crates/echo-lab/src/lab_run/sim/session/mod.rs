//! Persistent voice session journeys on the delivered bridge and native host:
//! listening between replies, idle expiry, and the agent's session tools.
#[path = "audio/journey.rs"]
pub(in crate::lab_run) mod audio;
#[cfg(test)]
mod catalog_measurement_tests;
mod duplex;
pub(in crate::lab_run) mod goodbye;
mod goodbye_oracle;
#[path = "duplex/in_session.rs"]
pub(in crate::lab_run) mod in_session;
mod oracle;
#[path = "photo_edit/journey.rs"]
pub(in crate::lab_run) mod photo_edit;
#[path = "duplex/presence.rs"]
pub(in crate::lab_run) mod presence;
mod provider;
pub(in crate::lab_run) mod time_answers;
#[path = "duplex/timer.rs"]
pub(in crate::lab_run) mod timer;
#[path = "duplex/wake.rs"]
pub(in crate::lab_run) mod wake;
#[path = "duplex/wake_live.rs"]
pub(in crate::lab_run) mod wake_live;
#[path = "duplex/watch_file.rs"]
pub(in crate::lab_run) mod watch_file;
mod world;
use super::{controlled, selectors};
use crate::lab_run::{Driver, Step, run_options::Options, run_report::Artifacts};
use serde_json::{Value, json};

pub const FIRST: &str = super::m3::FIRST;
pub const SECOND: &str = super::m3::SECOND;

pub(in crate::lab_run) fn wake_driver<'a>(
    options: &'a Options,
    id: Option<&str>,
) -> Option<Result<Box<dyn Driver + 'a>, String>> {
    match id? {
        wake::ID => Some(wake::RemoteWake::new(options).map(|driver| Box::new(driver) as _)),
        presence::ID => Some(presence::PresenceWatch::new(options).map(|driver| Box::new(driver) as _)),
        wake_live::ID => Some(wake_live::RemoteLive::new(options).map(|driver| Box::new(driver) as _)),
        id @ (watch_file::ID | watch_file::PARK_ID) => {
            Some(watch_file::FileWatch::new(options, id).map(|driver| Box::new(driver) as _))
        }
        timer::ID => Some(timer::DurableTimer::new(options).map(|driver| Box::new(driver) as _)),
        id @ (in_session::ID
        | in_session::ALARM_ID
        | in_session::HANDBACK_ID
        | in_session::VOICE_STOP_ID
        | in_session::TEXT_START_ID
        | in_session::TEXT_DEAF_ID) => {
            Some(in_session::LoopJourney::new(options, id).map(|driver| Box::new(driver) as _))
        }
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Journey {
    Turns,
    Idle,
    Extend,
    LongWait,
    End,
    Dispatch,
    Limits,
    Recovery,
    ActiveMedia,
    LongQuestion,
}

const JOURNEYS: [(&str, Journey); 10] = [
    ("session-two-turns", Journey::Turns),
    ("session-idle-timeout", Journey::Idle),
    ("session-extend-capped", Journey::Extend),
    ("session-extend-reconnected", Journey::LongWait),
    ("session-end-after-reply", Journey::End),
    ("session-dispatch-waits", Journey::Dispatch),
    ("session-delegation-limits", Journey::Limits),
    ("session-delegation-recovery", Journey::Recovery),
    ("session-delegation-media-ceiling", Journey::ActiveMedia),
    ("session-long-question-answered", Journey::LongQuestion),
];

const LONG_ANSWER: &str = "The twelve checks are complete.";
const LONG_CALLS: usize = 12;
const LONG_WAIT_MS: u64 = 61_000;
const RECOVERY_MAX_SECONDS: u64 = 90;
/// The call seen on the Echo: a 44 s question, a hand-off resolved ten
/// seconds later and an answer that starts past 60 s from the wake.
const QUESTION_MS: u64 = 44_000;
const HANDOFF_MS: u64 = 10_000;
const HANDBACK_MS: u64 = 8_000;

fn journey(id: &str) -> Option<Journey> {
    JOURNEYS
        .iter()
        .find(|(name, _)| *name == id)
        .map(|(_, journey)| *journey)
}

pub fn admits(id: &str) -> bool {
    journey(id).is_some()
}

pub fn utterance(value: &str) -> Result<Step, String> {
    if !matches!(value, FIRST | SECOND) {
        return Err("session: no synthetic marker for this utterance".into());
    }
    Ok(Step::SayText(value.into()))
}

impl Journey {
    /// Each delegated turn: scripted session-tool calls, then one answer.
    fn script(self) -> Value {
        match self {
            Self::Turns => json!([[{"say":"It is noon."}], [{"say":"It is Tuesday."}]]),
            Self::Idle => json!([[{"say":"It is noon."}]]),
            Self::LongQuestion => json!([[{"say":"It is noon.","wait_for_release":true}]]),
            // The user is heard again while the delegated model request is pending.
            Self::Dispatch => json!([[{"say":"It is noon.","heard":"What day is it?"}]]),
            Self::Extend | Self::LongWait => json!([[
                {"call":"extend_session","arguments":{"seconds":100}},
                {"call":"extend_session","arguments":{"seconds":100}},
                {"say":"I will keep listening."}
            ]]),
            // The runner's guidance: end, then an empty reply. The end also
            // interrupts the turn, so nothing it might say later is owed.
            Self::End => json!([[{"call":"end_session","arguments":{}}, {"silent":true}]]),
            Self::Limits => {
                let mut steps = vec![json!({"call":"extend_session","arguments":{"seconds":1}}); LONG_CALLS];
                steps.push(json!({"say":LONG_ANSWER,"wait_for_release":true}));
                json!([steps])
            }
            Self::Recovery | Self::ActiveMedia => json!([
                [{"say":"This stale answer must never play.","wait_for_release":true,"abandoned":true}],
                [{"say":"The new wake was answered.","wait_for_release":self == Self::ActiveMedia}]
            ]),
        }
    }

    /// The configured run cap, when the journey changes the example default.
    fn max(self) -> Option<u64> {
        match self {
            Self::Extend => Some(12),
            Self::LongWait => Some(60),
            Self::Limits => Some(90),
            Self::Recovery | Self::ActiveMedia => Some(RECOVERY_MAX_SECONDS),
            _ => None,
        }
    }

    fn budgets(self) -> Value {
        match self.max() {
            Some(max) => json!({"session_listen_seconds":3,"session_max_seconds":max}),
            None => json!({"session_listen_seconds":3}),
        }
    }

    fn utterances(self) -> usize {
        if self == Self::Turns || self.recovers() { 2 } else { 1 }
    }

    fn recovers(self) -> bool {
        matches!(self, Self::Recovery | Self::ActiveMedia)
    }

    fn trace_run(self) -> Option<&'static str> {
        (!self.recovers()).then_some("run-1")
    }
}

pub struct Persistent<'a> {
    options: &'a Options,
    journey: Journey,
    runtime: tokio::runtime::Runtime,
    world: world::World,
    launched: bool,
    deadline: tokio::time::Instant,
    traces: Vec<Vec<Value>>,
}

impl<'a> Persistent<'a> {
    pub fn new(options: &'a Options) -> Result<Self, String> {
        let scenario = crate::lab_validate::load(&options.scenarios[0])?;
        let journey = scenario["id"]
            .as_str()
            .and_then(journey)
            .ok_or("session: unknown journey")?;
        if scenario["budgets"] != journey.budgets() {
            return Err(format!("session: requires budgets {}", journey.budgets()));
        }
        Ok(Self {
            options,
            journey,
            runtime: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .map_err(|_| "session: cannot start runtime")?,
            world: world::World::default(),
            launched: false,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(120),
            traces: vec![],
        })
    }

    async fn step(world: &mut world::World, journey: Journey, step: &Step) -> Result<(), String> {
        let expected = [FIRST, SECOND];
        match step {
            Step::SayText(text) if world.turns < journey.utterances() && text == expected[world.turns] => {
                world.turn().await
            }
            Step::Trace(values) if world.turns == journey.utterances() => {
                world.finish().await?;
                selectors::check(&world.trace.records, &selectors::parse(values)?, journey.trace_run())
            }
            Step::Budget(name, value) => {
                let configured = journey.budgets()[name].as_f64();
                if configured.map(f64::to_bits) == Some(value.to_bits()) {
                    Ok(())
                } else {
                    Err(format!(
                        "session: budget {name} differs from the launched configuration"
                    ))
                }
            }
            _ => Err("session: unsupported step or invalid conversation phase".into()),
        }
    }
}

impl Driver for Persistent<'_> {
    fn execute(&mut self, step: &Step, _: usize, _: Option<&Step>, artifacts: &mut Artifacts) -> Result<(), String> {
        self.runtime.block_on(controlled(
            async {
                if !self.launched {
                    self.launched = true;
                    let bridge = self
                        .options
                        .bridge
                        .as_deref()
                        .ok_or("session: missing production bridge")?;
                    self.world
                        .start(
                            (self.options.python.as_str(), bridge),
                            &artifacts.root.join("session.private"),
                            self.journey,
                            &self.journey.script(),
                        )
                        .await?;
                }
                Self::step(&mut self.world, self.journey, step).await
            },
            self.options.cancel.as_deref(),
            self.deadline,
        ))?;
        if let Step::Trace(values) = step {
            self.traces.push(values.clone());
        }
        Ok(())
    }

    fn close(&mut self, artifacts: &mut Artifacts) -> Result<(), String> {
        let cleanup = self.runtime.block_on(self.world.close());
        for address in &self.world.endpoints {
            artifacts.endpoint(*address)?;
        }
        for record in &self.world.trace.records {
            artifacts.observation(record)?;
        }
        cleanup?;
        for values in &self.traces {
            selectors::check(
                &self.world.trace.records,
                &selectors::parse(values)?,
                self.journey.trace_run(),
            )?;
        }
        let observed = self.world.models.clone();
        let summary = oracle::check(
            self.journey,
            &oracle::Evidence {
                records: &self.world.trace.records,
                wire: &self.world.wire,
                models: &observed,
                snapshot: &self.world.snapshot,
                turns: self.world.turns,
            },
        )?;
        if self.world.snapshot["model_receipts"] != json!(observed.len()) {
            return Err("session: provider snapshot and observed model requests differ".into());
        }
        artifacts.event("session.journey", None, Some(&summary.to_string()))?;
        artifacts.checks.insert("session_journey".into(), true);
        Ok(())
    }
}
