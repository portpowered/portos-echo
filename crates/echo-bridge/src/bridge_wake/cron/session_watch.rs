use super::{
    Schedule, ScreenTimer, Timers,
    condition::{Condition, Reading},
    management::{bad_arguments, success, tool_result},
    timer_tool::{present, refusal, valid_params},
    timestamp,
};
use crate::{
    bridge_wake::admission::{RemoteEnd, Voice},
    bridge_wake::{
        PendingWake, Settlement, Wake, WakeMode, WakeOrigin,
        park::{Episode, Phase},
        text,
    },
    bridge_world::SessionPort,
};
use echo_agent_api::{ToolError, ToolResult};
use echo_svc_cron::{Arm, ArmedBy, CronError, Due, Entry, Kind, Scope, WakeId};
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    sync::{Arc, PoisonError},
    time::Duration,
};
use tokio::time::Instant;

pub(super) struct Watch {
    pub(super) token: Arc<()>,
    owner: Option<RemoteEnd>,
    run_id: Option<String>,
    pub(super) condition: Condition,
}

pub(super) const MIN_TIMEOUT: u32 = 10;
pub(super) const MAX_TIMEOUT: u32 = 7200;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WatchArgs {
    label: String,
    on: Value,
    prompt: String,
    #[serde(default, deserialize_with = "present")]
    params: Option<Map<String, Value>>,
    timeout_seconds: u32,
    #[serde(default = "speak_by_default")]
    speak: bool,
}

const fn speak_by_default() -> bool {
    true
}

impl Timers {
    pub(crate) fn screen_waiting(&self) -> Option<ScreenTimer> {
        let entries = self.0.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let schedule = entries.as_ref().ok()?;
        let (owner, run, deadline) = self.0.voice.get()?.waiting_park()?;
        let label = schedule.cron.list().into_iter().find_map(|entry| {
            let watch = schedule.watches.get(&entry.id)?;
            watch.belongs_to(&owner).then_some(entry.label.unwrap_or(entry.id.0))
        })?;
        let covered = schedule.presence.as_ref().is_some_and(|motion| motion.covered)
            && schedule
                .watches
                .values()
                .any(|watch| watch.belongs_to(&owner) && watch.condition.presence());
        let status = if covered { " (camera covered)" } else { "" };
        let ends = timestamp(self.0.clock)
            .ok()?
            .checked_add(deadline.saturating_duration_since(Instant::now()))
            .ok()?;
        Some(ScreenTimer {
            id: WakeId(format!("park-{run}")),
            label: format!("Waiting: {label}{status}"),
            ends_at_ms: ends.as_millisecond(),
        })
    }

    pub(super) async fn start_watch(&self, args: Value, run: Option<&Arc<()>>) -> Result<ToolResult, ToolError> {
        let Ok(args) = serde_json::from_value::<WatchArgs>(args) else {
            return Ok(bad_arguments());
        };
        if !(MIN_TIMEOUT..=MAX_TIMEOUT).contains(&args.timeout_seconds) || !valid_params(args.params.as_ref()) {
            return Ok(bad_arguments());
        }
        let Some(token) = run.filter(|token| self.watch_run_active(token)) else {
            return Ok(no_session());
        };
        let condition = match self.0.conditions.arm(args.on, self.0.presence_camera.is_some()).await {
            Ok(condition) => condition,
            Err(refused) => return Ok(refused),
        };
        tool_result(self.modify(|schedule, now, instant| {
            self.retire_watches(schedule);
            self.retire_loops(schedule, instant);
            if !self.watch_run_active(token) {
                return Ok(no_session());
            }
            let deadline = now
                .checked_add(Duration::from_secs(u64::from(args.timeout_seconds)))
                .map_err(|_| CronError::InPast)?;
            let id = schedule.cron.arm_watch(
                Entry {
                    kind: Kind::Watch(condition.spec()),
                    scope: Scope::Session,
                    prompt: args.prompt,
                    params: args.params,
                    label: Some(args.label.clone()),
                },
                deadline,
                Arm {
                    at: now,
                    by: ArmedBy::Runner,
                    speak: args.speak,
                },
            )?;
            let watch = Watch {
                token: token.clone(),
                owner: self.0.voice.get().and_then(Voice::remote_end),
                run_id: self.0.trace.current_run().ok().flatten(),
                condition,
            };
            self.record_watch(&watch, &id, "watch.armed", None);
            schedule.watches.insert(id.clone(), watch);
            Ok(success(json!({"id":id.0,"label":args.label,"state":"armed"})))
        }))
    }

    fn watch_run_active(&self, token: &Arc<()>) -> bool {
        self.world().loop_session(token).is_some()
            && !self
                .0
                .voice
                .get()
                .and_then(Voice::remote_end)
                .is_some_and(|end| end.requested())
    }

    pub(super) fn retire_watches(&self, schedule: &mut Schedule) {
        schedule.watches.retain(|id, watch| {
            let active = watch.owner.as_ref().map_or_else(
                || self.watch_run_active(&watch.token),
                |owner| {
                    self.watch_run_active(&watch.token)
                        || (!owner.requested()
                            && self
                                .0
                                .voice
                                .get()
                                .and_then(Voice::park_scope)
                                .is_some_and(|current| current.same_session(owner)))
                },
            );
            if !active {
                schedule.cron.cancel(id);
            }
            active
        });
    }

    pub(super) fn watch_read(
        &self,
        schedule: &mut Schedule,
        voice: &Voice,
        id: &WakeId,
        reading: Reading,
        wall: Timestamp,
    ) {
        let Some(watch) = schedule.watches.get_mut(id) else {
            return;
        };
        if let Some(facts) = watch.condition.complete(reading, true)
            && let Some(mut due) = schedule.cron.finish_watch(id, wall)
        {
            let facts = (wall < due.at).then_some(facts);
            self.post_watch(schedule, voice, &mut due, facts);
        }
    }

    pub(super) fn post_watch(&self, schedule: &mut Schedule, voice: &Voice, due: &mut Due, facts: Option<Value>) {
        let Some(watch) = schedule.watches.remove(&due.id) else {
            return;
        };
        if watch.owner.is_none() && !self.watch_run_active(&watch.token) {
            return;
        }
        let method = facts.as_ref().and_then(|facts| facts["presence"]["method"].as_str());
        self.record_watch(&watch, &due.id, "watch.fired", method);
        let wake = Wake {
            origin: WakeOrigin::Watch,
            text: text::scheduled_text(due, &self.0.zone),
            params: text::wake_params(
                due.params.take(),
                Some(facts.unwrap_or_else(|| json!({"timedOut":true}))),
            ),
            speak: due.arm.speak,
            mode: WakeMode::InjectOnly,
            loop_id: None,
        };
        let pending = PendingWake::new(wake, Some(self.0.trace.clone()), None);
        if let Err(pending) = voice.inject_scoped(pending, Some(&watch.token), watch.owner.as_ref()) {
            if let Some(owner) = watch
                .owner
                .filter(|owner| !owner.requested() && voice.remote_end().is_some_and(|scope| scope.same_session(owner)))
            {
                let deliveries = schedule.watch_deliveries.get_or_insert_with(|| (owner.clone(), 0));
                if !deliveries.0.same_session(&owner) {
                    *deliveries = (owner.clone(), 0);
                }
                deliveries.1 += 1;
                schedule.pending.push_back((*pending, owner));
            } else {
                pending.settle(Settlement::SessionEnded);
            }
        }
    }

    fn record_watch(&self, watch: &Watch, id: &WakeId, event: &str, method: Option<&str>) {
        let mut fields = json!({"id":id.0,"source":watch.condition.source()});
        if let Some(method) = method {
            fields["method"] = json!(method);
        }
        let _ = self.0.trace.clone().record(event, watch.run_id.as_deref(), fields);
    }

    pub(in crate::bridge_wake) fn request_park(&self, port: &SessionPort) {
        let Some(voice) = self.0.voice.get() else { return };
        let Ok(Some(run)) = self.0.trace.current_run() else {
            return;
        };
        let _ = self.modify(|schedule, _, now| {
            self.retire_watches(schedule);
            voice.request_park(|owner| {
                if !has_watches(schedule, owner) {
                    return None;
                }
                let cap = self.0.park_max;
                Some(Episode {
                    phase: Phase::Closing,
                    handle: port.park(now + cap)?,
                    trace: self.0.trace.clone(),
                    run,
                    cap,
                })
            });
            Ok(())
        });
    }

    pub(in crate::bridge_wake) fn commit_park(&self) {
        let Some(voice) = self.0.voice.get() else { return };
        let Some(owner) = voice.park_scope() else { return };
        let _ = self.modify(|schedule, _, _| {
            let count = schedule
                .watches
                .values()
                .filter(|watch| watch.belongs_to(&owner))
                .count();
            voice.commit_park(count);
            Ok(())
        });
        self.world().timer_due.notify_one();
    }

    pub(super) fn take_parked_wake(&self) -> Option<(PendingWake, RemoteEnd)> {
        self.modify(|schedule, _, _| Ok(schedule.pending.pop_front()))
            .ok()
            .flatten()
    }

    pub(super) fn watch_delivered(&self, owner: &RemoteEnd) {
        let _ = self.modify(|schedule, _, _| {
            if let Some((scope, count)) = &mut schedule.watch_deliveries
                && scope.same_session(owner)
            {
                *count -= 1;
                if *count == 0 {
                    schedule.watch_deliveries = None;
                }
            }
            Ok(())
        });
    }

    pub(super) fn finish_empty_park(&self, voice: &Voice) {
        let Some(owner) = voice.park_scope() else { return };
        let _ = self.modify(|schedule, _, _| {
            if !has_watches(schedule, &owner)
                && !schedule
                    .watch_deliveries
                    .as_ref()
                    .is_some_and(|(scope, _)| scope.same_session(&owner))
            {
                voice.finish_empty_park(&owner);
            }
            Ok(())
        });
    }

    pub(in crate::bridge_wake) fn armed_summary(&self) -> String {
        self.modify(|schedule, _, _| {
            self.retire_watches(schedule);
            let mut lines = String::new();
            for wake in schedule.cron.list() {
                use std::fmt::Write as _;
                let label = wake.label.as_deref().unwrap_or(&wake.id.0);
                let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
                let _ = writeln!(lines, "{}: {label}", wake.kind);
            }
            Ok(lines.trim_end().to_owned())
        })
        .unwrap_or_default()
    }

    pub(in crate::bridge_wake) fn refresh_presence_after_resume(&self) {
        if self.0.presence_camera.is_some() {
            self.world().timer_due.notify_one();
        }
    }

    pub(in crate::bridge_wake) fn resume_watches(&self, owner: &RemoteEnd) {
        let Some(token) = self.world().run_token() else { return };
        let _ = self.modify(|schedule, _, _| {
            for watch in schedule.watches.values_mut().filter(|watch| watch.belongs_to(owner)) {
                watch.token = token.clone();
            }
            Ok(())
        });
    }
}

impl Watch {
    fn belongs_to(&self, owner: &RemoteEnd) -> bool {
        self.owner.as_ref().is_some_and(|scope| scope.same_session(owner))
    }
}

fn has_watches(schedule: &Schedule, owner: &RemoteEnd) -> bool {
    schedule.watches.values().any(|watch| watch.belongs_to(owner))
}

fn no_session() -> ToolResult {
    refusal("no_session", "Arm this watch while a voice call is open.")
}
