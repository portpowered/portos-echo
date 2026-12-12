use super::{
    Schedule, ScreenTimer, Timers,
    condition::{Condition, Poll, Reading},
    management::{bad_arguments, success, tool_result},
    timer_tool::{present, refusal, spoken_duration, valid_params},
};
use crate::bridge_wake::admission::{RemoteEnd, Voice};
use crate::bridge_wake::{LoopCapture, PendingWake, Wake, WakeMode, WakeOrigin};
use echo_agent_api::{ToolError, ToolResult};
use echo_core_api::{SessionHandle, TimersCommand, TimersEvent};
use echo_svc_cron::{CronError, Due, Entry, Kind, Scope, WakeId};
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{sync::watch, time::Instant};

/// A tick's listen window lapses this long before the next tick fires, so its
/// device run ends before that tick's reply opens playback: `hassmic-end`
/// would abort the reply, and the run is held until it settles.
const LAPSE_LEAD: Duration = Duration::from_millis(500);

pub(super) struct Loop {
    session: SessionHandle,
    token: Arc<()>,
    run_id: Option<String>,
    pub(super) cap: Instant,
    period: Duration,
    remote_end: Option<RemoteEnd>,
    condition: Option<Condition>,
    final_tick: Option<FinalTick>,
    capture: Option<watch::Sender<()>>,
}

struct FinalTick {
    settled: Arc<AtomicBool>,
    condition_fired: bool,
    screen: Option<ScreenTimer>,
}

#[derive(Clone, Copy)]
pub(super) enum StopReason {
    Cap,
    Condition,
    Delegate,
    PortOs,
    Screen,
    Session,
    Voice,
}

impl StopReason {
    fn name(self) -> &'static str {
        match self {
            Self::Cap => "cap",
            Self::Condition => "condition",
            Self::Delegate => "delegate",
            Self::PortOs => "portos",
            Self::Screen => "screen",
            Self::Session => "session",
            Self::Voice => "voice",
        }
    }
}

/// What a tick asks of the voice, in its header.
pub(crate) const TICK_ASK: &str =
    "say one short new line now, unlike earlier ticks · if the user says they are up or asks to stop, call stop_loop";

/// Every tick is spoken: a shorter period talks over its own replies.
pub(super) const MIN_PERIOD_SECONDS: u64 = 15;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartArgs {
    label: String,
    every_seconds: u64,
    prompt: String,
    #[serde(default, deserialize_with = "present")]
    params: Option<Map<String, Value>>,
    #[serde(default, deserialize_with = "present")]
    max_minutes: Option<u32>,
    #[serde(default, deserialize_with = "present")]
    max_fires: Option<u32>,
    #[serde(default, deserialize_with = "present")]
    until: Option<Value>,
}

impl StartArgs {
    fn parse(value: Value) -> Result<Self, ToolResult> {
        let args = serde_json::from_value::<Self>(value).map_err(|_| bad_arguments())?;
        if args.max_minutes.is_some_and(|minutes| !(1..=30).contains(&minutes))
            || args.max_fires == Some(0)
            || !valid_params(args.params.as_ref())
        {
            return Err(bad_arguments());
        }
        if args.every_seconds < MIN_PERIOD_SECONDS {
            return Err(refusal("period_too_short", "Choose a period of at least 15 seconds."));
        }
        Ok(args)
    }
}

impl Timers {
    pub(super) async fn start_loop(&self, args: Value, token: Option<&Arc<()>>) -> Result<ToolResult, ToolError> {
        let mut args = match StartArgs::parse(args) {
            Ok(args) => args,
            Err(refused) => return Ok(refused),
        };
        let Some(token) = token else { return Ok(no_session()) };
        if self.world().loop_session(token).is_none() {
            return Ok(no_session());
        }
        let condition = match args.until.take() {
            Some(until) => match self.0.conditions.arm(until, self.0.presence_camera.is_some()).await {
                Ok(condition) => Some(condition),
                Err(refused) => return Ok(refused),
            },
            None => None,
        };
        let span = args.max_minutes.map_or(self.0.loop_max, |minutes| {
            self.0.loop_max.min(Duration::from_secs(u64::from(minutes) * 60))
        });
        tool_result(self.modify(|schedule, now, instant| {
            self.retire_loops(schedule, instant);
            self.retire_watches(schedule);
            let Some(session) = self.world().loop_session(token) else {
                return Ok(no_session());
            };
            let remote_end = self.0.voice.get().and_then(Voice::remote_end);
            if remote_end.as_ref().is_some_and(RemoteEnd::requested) {
                return Ok(no_session());
            }
            let entry = Loop {
                session,
                token: token.clone(),
                run_id: self.0.trace.current_run().ok().flatten(),
                cap: instant + span,
                period: Duration::from_secs(args.every_seconds),
                remote_end,
                condition,
                final_tick: None,
                capture: Some(watch::channel(()).0),
            };
            self.arm_loop(schedule, now, args, entry)
        }))
    }

    fn arm_loop(
        &self,
        schedule: &mut Schedule,
        now: Timestamp,
        args: StartArgs,
        entry: Loop,
    ) -> Result<ToolResult, CronError> {
        let period = Duration::from_secs(args.every_seconds);
        let id = schedule.cron.arm(
            Entry {
                kind: Kind::Every {
                    period,
                    max_fires: args.max_fires,
                    until: None,
                },
                scope: Scope::Session,
                prompt: args.prompt,
                params: args.params,
                label: Some(args.label.clone()),
            },
            now,
        )?;
        let session = entry.session;
        schedule.loops.insert(id.clone(), entry);
        if !self.refresh_hold(schedule, session) {
            schedule.loops.remove(&id);
            schedule.cron.cancel(&id);
            return Ok(no_session());
        }
        if let Some(entry) = schedule.loops.get(&id) {
            self.record_loop(entry, "loop.started", json!({"id":id.0, "every_s":args.every_seconds}));
        }
        Ok(success(
            json!({"id":id.0,"label":args.label,"every":spoken_duration(period)}),
        ))
    }

    fn refresh_hold(&self, schedule: &Schedule, session: SessionHandle) -> bool {
        let until = schedule
            .loops
            .values()
            .filter(|entry| entry.session == session)
            .map(|entry| entry.cap)
            .max();
        self.world().set_loop_hold(session, until)
    }

    pub(super) fn poll(&self, voice: &Voice) -> Vec<super::Claimed> {
        let mut deliveries = Vec::new();
        let result = self.modify(|schedule, wall, now| {
            self.flush_timer_settlements(schedule, now);
            self.retire_loops(schedule, now);
            self.retire_watches(schedule);
            self.poll_presence(schedule, voice, wall, now);
            while let Some(mut claim) = self.claim_due(schedule, wall)? {
                let due = &mut claim.due;
                if due.kind == "watch" {
                    self.post_watch(schedule, voice, due, None);
                } else if due.loop_id.is_none() {
                    deliveries.push(claim);
                } else if let Some(entry) = schedule.loops.get_mut(&due.id) {
                    self.post_tick(entry, voice, due, StopReason::Cap, wall);
                }
            }
            self.retire_loops(schedule, now);
            Ok(())
        });
        if result.is_err() {
            self.record_store_failed("due");
        }
        deliveries
    }

    fn post_tick(&self, entry: &mut Loop, voice: &Voice, due: &mut Due, reason: StopReason, wall: Timestamp) {
        if self.world().loop_session(&entry.token) != Some(entry.session) {
            return;
        }
        let last = due.last_tick;
        // The final tick gets the same turn-boundary admission as any other
        // tick. Its receipt releases the hold after delivery or refusal.
        let Some(wake) = self.loop_wake(due) else { return };
        let receipt: Option<super::super::live::Receipt> = last.then(|| {
            let settled = Arc::new(AtomicBool::new(false));
            entry.condition = None;
            entry.final_tick = Some(FinalTick {
                settled: settled.clone(),
                condition_fired: matches!(reason, StopReason::Condition),
                screen: matches!(reason, StopReason::Cap).then(|| ScreenTimer {
                    id: due.id.clone(),
                    label: due.label.clone().unwrap_or_default(),
                    ends_at_ms: due.at.as_millisecond(),
                }),
            });
            let world = self.world();
            Box::new(move |_, _| {
                settled.store(true, Ordering::Release);
                world.timer_due.notify_one();
            }) as super::super::live::Receipt
        });
        let mut pending = PendingWake::new(wake, Some(self.0.trace.clone()), receipt);
        if entry.condition_fired() {
            entry.capture = None;
        }
        // A tick's listen window ends before the next tick, timed from this
        // tick's schedule, not from a late poll: past it the next tick's reply
        // plays and the device microphone hears nobody.
        if !last {
            let next = (due.at + entry.period).duration_since(wall);
            let next = Duration::try_from(next).unwrap_or_default().saturating_sub(LAPSE_LEAD);
            pending.capture = entry.capture.as_ref().map(|lifetime| LoopCapture {
                cap: entry.cap.min(Instant::now() + next),
                lifetime: lifetime.subscribe(),
            });
        }
        if let Err(pending) = voice.inject_for(pending, Some(&entry.token)) {
            pending.settle(crate::bridge_wake::Settlement::SessionEnded);
        }
        if entry.condition_fired() {
            self.record_stop(entry, &due.id, StopReason::Condition);
        }
    }

    pub(super) fn loop_wake(&self, due: &mut Due) -> Option<Wake> {
        let tick = due.tick?;
        let command = self.world().timer_event(TimersEvent::Due {
            id: &due.id,
            session: true,
        });
        if command != Some(TimersCommand::DeliverWake { id: due.id.clone() }) {
            return None;
        }
        Some(Wake {
            origin: WakeOrigin::Loop,
            text: format!(
                "[Loop {} · tick {tick} · {TICK_ASK}]\n{} (tick {tick})",
                due.id.0, due.prompt
            ),
            params: due.params.take(),
            speak: true,
            mode: WakeMode::InjectOnly,
            loop_id: due.loop_id.clone(),
        })
    }

    pub(super) fn start_conditions(&self) -> Vec<Poll> {
        self.modify(|schedule, _, now| {
            self.retire_loops(schedule, now);
            self.retire_watches(schedule);
            let loops = schedule
                .loops
                .iter_mut()
                .filter_map(|(id, entry)| entry.condition.as_mut()?.start(id, now));
            let watches = schedule
                .watches
                .iter_mut()
                .filter_map(|(id, watch)| watch.condition.start(id, now));
            Ok(loops.chain(watches).collect())
        })
        .unwrap_or_default()
    }

    pub(super) fn condition_read(&self, voice: &Voice, id: &WakeId, reading: Reading) {
        let _ = self.modify(|schedule, wall, now| {
            self.retire_loops(schedule, now);
            self.retire_watches(schedule);
            if schedule.watches.contains_key(id) {
                self.watch_read(schedule, voice, id, reading, wall);
                return Ok(());
            }
            if let Some(facts) = schedule
                .loops
                .get_mut(id)
                .and_then(|entry| entry.condition.as_mut())
                .and_then(|condition| condition.complete(reading, false))
            {
                self.finish_condition_loop(schedule, voice, id, wall, facts);
                self.retire_loops(schedule, now);
            }
            Ok(())
        });
    }

    pub(super) fn finish_condition_loop(
        &self,
        schedule: &mut Schedule,
        voice: &Voice,
        id: &WakeId,
        wall: Timestamp,
        facts: Value,
    ) {
        if let Some(entry) = schedule.loops.get_mut(id)
            && let Some(mut due) = schedule.cron.finish_loop(id, wall)
        {
            due.params = super::super::text::wake_params(due.params, Some(facts));
            self.post_tick(entry, voice, &mut due, StopReason::Condition, wall);
        }
    }

    pub(super) fn retire_loops(&self, schedule: &mut Schedule, now: Instant) {
        let world = self.world();
        let retired: Vec<_> = schedule
            .loops
            .iter()
            .filter_map(|(id, entry)| Some((id.clone(), entry.stop_reason(&world, now)?)))
            .collect();
        for (id, by) in retired {
            self.retire_loop(schedule, &id, by);
        }
    }

    pub(super) fn retire_loop(&self, schedule: &mut Schedule, id: &WakeId, by: StopReason) {
        let Some(mut entry) = schedule.loops.remove(id) else {
            return;
        };
        entry.capture = None;
        if let Some(voice) = self.0.voice.get() {
            voice.live_wakes().discard_loop(&entry.token, id);
        }
        schedule.cron.cancel(id);
        if !entry.condition_fired() {
            self.record_stop(&entry, id, by);
        }
        self.refresh_hold(schedule, entry.session);
    }

    pub(super) fn stop_matching(
        &self,
        schedule: &mut Schedule,
        id: Option<&WakeId>,
        token: Option<&Arc<()>>,
        reason: StopReason,
    ) -> Vec<WakeId> {
        let Some(session) = token.and_then(|token| self.world().loop_session(token)) else {
            return Vec::new();
        };
        let matching: Vec<_> = schedule
            .loops
            .iter()
            .filter(|(key, entry)| {
                entry.session == session && !entry.condition_fired() && id.is_none_or(|id| *key == id)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in &matching {
            self.retire_loop(schedule, id, reason);
        }
        matching
    }

    pub(super) fn shutdown_session_wakes(&self) {
        let _ = self.modify(|schedule, _, now| {
            self.retire_loops(schedule, now);
            schedule.watches.clear();
            schedule.cron.cancel_session();
            let remaining: Vec<_> = schedule.loops.keys().cloned().collect();
            for id in remaining {
                self.retire_loop(schedule, &id, StopReason::Session);
            }
            Ok(())
        });
    }

    fn record_loop(&self, entry: &Loop, event: &str, fields: Value) {
        let _ = self.0.trace.clone().record(event, entry.run_id.as_deref(), fields);
    }

    fn record_stop(&self, entry: &Loop, id: &WakeId, by: StopReason) {
        self.record_loop(entry, "loop.stopped", json!({"id":id.0,"by":by.name()}));
    }
}

impl Loop {
    pub(super) fn presence(&self) -> bool {
        self.condition.as_ref().is_some_and(Condition::presence)
    }

    pub(super) fn presence_facts(&self, motion: &super::presence::Motion) -> Option<echo_svc_cron::presence::Facts> {
        self.condition.as_ref()?.presence_facts(motion)
    }

    pub(super) fn condition_fired(&self) -> bool {
        self.final_tick.as_ref().is_some_and(|tick| tick.condition_fired)
    }

    pub(super) fn screen_final_tick(&self) -> Option<ScreenTimer> {
        self.final_tick.as_ref()?.screen.clone()
    }

    pub(super) fn condition_deadline(&self) -> Option<Instant> {
        self.condition.as_ref()?.deadline()
    }

    fn stop_reason(&self, world: &crate::bridge_world::Controller, now: Instant) -> Option<StopReason> {
        if self.remote_end.as_ref().is_some_and(RemoteEnd::requested) {
            return Some(StopReason::PortOs);
        }
        if self.cap <= now {
            return Some(StopReason::Cap);
        }
        if world.loop_session(&self.token) != Some(self.session) {
            return Some(StopReason::Session);
        }
        self.final_tick
            .as_ref()
            .filter(|tick| tick.settled.load(Ordering::Acquire))
            .map(|tick| {
                if tick.condition_fired {
                    StopReason::Condition
                } else {
                    StopReason::Cap
                }
            })
    }
}

fn no_session() -> ToolResult {
    refusal("no_session", "Start this loop while a voice call is open.")
}
