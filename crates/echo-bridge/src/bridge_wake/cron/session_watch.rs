use super::{
    Schedule, Timers,
    condition::{Condition, Reading},
    management::{bad_arguments, success, tool_result},
    timer_tool::{present, refusal, valid_params},
};
use crate::{
    bridge_endpoint::voice::Voice,
    bridge_wake::{PendingWake, Settlement, Wake, WakeMode, WakeOrigin, text},
};
use echo_agent_api::{ToolError, ToolResult};
use echo_svc_cron::{Arm, ArmedBy, CronError, Due, Entry, Kind, Scope, WakeId};
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{sync::Arc, time::Duration};

pub(super) struct Watch {
    pub(super) token: Arc<()>,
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
        let condition = match self.0.conditions.arm(args.on).await {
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
                run_id: self.0.trace.current_run().ok().flatten(),
                condition,
            };
            self.record_watch(&watch, &id, "watch.armed");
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
            let active = self.watch_run_active(&watch.token);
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
        if !self.watch_run_active(&watch.token) {
            return;
        }
        self.record_watch(&watch, &due.id, "watch.fired");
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
        if let Err(pending) = voice.inject_for(pending, Some(&watch.token)) {
            pending.settle(Settlement::SessionEnded);
        }
    }

    fn record_watch(&self, watch: &Watch, id: &WakeId, event: &str) {
        let _ = self.0.trace.clone().record(
            event,
            watch.run_id.as_deref(),
            json!({"id":id.0,"source":watch.condition.source()}),
        );
    }
}

fn no_session() -> ToolResult {
    refusal("no_session", "Arm this watch while a voice call is open.")
}
