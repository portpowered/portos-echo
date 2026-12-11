use super::{
    Schedule, Timers,
    management::{bad_arguments, success, tool_result},
    timer_tool::{present, refusal, spoken_duration, valid_params},
};
use crate::bridge_endpoint::voice::Voice;
use crate::bridge_wake::{PendingWake, Wake, WakeMode, WakeOrigin};
use echo_agent_api::{ToolError, ToolResult};
use echo_core_api::{SessionHandle, TimersCommand, TimersEvent};
use echo_svc_cron::{Due, Entry, Kind, Scope};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::time::Instant;

pub(super) struct Loop {
    session: SessionHandle,
    token: Arc<()>,
    run_id: Option<String>,
    pub(super) cap: Instant,
    final_tick: Option<Arc<AtomicBool>>,
}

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
        if args.every_seconds < 5 {
            return Err(refusal("period_too_short", "Choose a period of at least five seconds."));
        }
        if args.until.is_some() {
            return Err(refusal("unavailable", "Use a time cap or a tick count for this loop."));
        }
        Ok(args)
    }
}

impl Timers {
    pub(super) fn start_loop(&self, args: Value, token: Option<&Arc<()>>) -> Result<ToolResult, ToolError> {
        let args = match StartArgs::parse(args) {
            Ok(args) => args,
            Err(refused) => return Ok(refused),
        };
        let Some(token) = token else { return Ok(no_session()) };
        let period = Duration::from_secs(args.every_seconds);
        let span = args.max_minutes.map_or(self.0.loop_max, |minutes| {
            self.0.loop_max.min(Duration::from_secs(u64::from(minutes) * 60))
        });
        tool_result(self.modify(|schedule, now, instant| {
            let world = self.world();
            let Some(session) = world.loop_session(token) else {
                return Ok(no_session());
            };
            let cap = instant + span;
            let entry = Entry {
                kind: Kind::Every {
                    period,
                    max_fires: args.max_fires,
                    until: None,
                },
                scope: Scope::Session,
                prompt: args.prompt,
                params: args.params,
                label: Some(args.label.clone()),
            };
            let id = schedule.cron.arm(entry, now)?;
            let run_id = self.0.trace.current_run().ok().flatten();
            let entry = Loop {
                session,
                token: token.clone(),
                run_id,
                cap,
                final_tick: None,
            };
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
        }))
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

    pub(super) fn poll(&self, voice: &Voice) -> Vec<Due> {
        let result = self.modify(|schedule, wall, now| {
            self.retire_loops(schedule, voice, now);
            let (mut due, missed) = schedule.cron.try_take_due(wall)?;
            due.retain_mut(|due| {
                if due.loop_id.is_none() {
                    return true;
                }
                if let Some(entry) = schedule.loops.get_mut(&due.id) {
                    self.post_tick(entry, voice, due);
                }
                false
            });
            self.retire_loops(schedule, voice, now);
            Ok((due, missed))
        });
        self.report_due(result)
    }

    fn post_tick(&self, entry: &mut Loop, voice: &Voice, due: &mut Due) {
        if self.world().loop_session(&entry.token) != Some(entry.session) {
            return;
        }
        let last = due.last_tick;
        // The final tick gets the same turn-boundary admission as any other
        // tick. Its receipt releases the hold after delivery or refusal.
        let Some(wake) = self.loop_wake(due) else { return };
        let receipt: Option<super::super::live::Receipt> = last.then(|| {
            let settled = Arc::new(AtomicBool::new(false));
            entry.final_tick = Some(settled.clone());
            let world = self.world();
            Box::new(move |_, _| {
                settled.store(true, Ordering::Release);
                world.timer_due.notify_one();
            }) as super::super::live::Receipt
        });
        let pending = PendingWake::new(wake, Some(self.0.trace.clone()), receipt);
        if let Err(pending) = voice.inject_for(pending, Some(&entry.token)) {
            pending.settle(crate::bridge_wake::Settlement::SessionEnded);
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
                "[Loop {} · tick {tick} · stop with stop_loop]\n{} (tick {tick})",
                due.id.0, due.prompt
            ),
            params: due.params.take(),
            speak: true,
            mode: WakeMode::InjectOnly,
            loop_id: due.loop_id.clone(),
        })
    }

    pub(super) fn retire_loops(&self, schedule: &mut Schedule, voice: &Voice, now: Instant) {
        let world = self.world();
        let retired: Vec<_> = schedule
            .loops
            .iter()
            .filter_map(|(id, entry)| Some((id.clone(), entry.stop_reason(&world, now)?)))
            .collect();
        let mut affected = Vec::new();
        for (id, by) in retired {
            let Some(entry) = schedule.loops.remove(&id) else {
                continue;
            };
            voice.live_wakes().discard_loop(&entry.token, &id);
            schedule.cron.cancel(&id);
            self.record_loop(&entry, "loop.stopped", json!({"id":id.0,"by":by}));
            affected.push(entry.session);
        }
        for session in affected {
            self.refresh_hold(schedule, session);
        }
    }

    fn record_loop(&self, entry: &Loop, event: &str, fields: Value) {
        let _ = self.0.trace.clone().record(event, entry.run_id.as_deref(), fields);
    }
}

impl Loop {
    fn stop_reason(&self, world: &crate::bridge_world::Controller, now: Instant) -> Option<&'static str> {
        if self.cap <= now
            || self
                .final_tick
                .as_ref()
                .is_some_and(|sent| sent.load(Ordering::Acquire))
        {
            Some("cap")
        } else if world.loop_session(&self.token) != Some(self.session) {
            Some("session")
        } else {
            None
        }
    }
}

fn no_session() -> ToolResult {
    refusal("no_session", "Start this loop while a voice call is open.")
}
