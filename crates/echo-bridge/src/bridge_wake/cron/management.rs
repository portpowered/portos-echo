use super::{
    Timers, local_time,
    session_loop::StopReason,
    session_watch::{MAX_TIMEOUT, MIN_TIMEOUT},
    timer_tool::{absolute, present, refusal, spoken_duration, timer_spec, valid_params},
};
use crate::bridge_codex::ClientTool;
use echo_agent_api::{ToolError, ToolResult, ToolSpec};
use echo_svc_cron::{Arm, ArmedBy, CronError, CronExpr, Entry, EntryEdit, Kind, Scope, WakeId};
use jiff::tz::TimeZone;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::sync::Arc;

#[derive(Clone, Copy)]
enum Tool {
    Timer,
    Schedule,
    Update,
    List,
    Cancel,
    Loop,
    StopLoop,
    Watch,
}

const RUNNER: [Tool; 8] = [
    Tool::Timer,
    Tool::Schedule,
    Tool::Update,
    Tool::List,
    Tool::Cancel,
    Tool::Loop,
    Tool::StopLoop,
    Tool::Watch,
];
const VOICE: [Tool; 4] = [Tool::Timer, Tool::List, Tool::Cancel, Tool::StopLoop];
pub(crate) const NAMES: [&str; RUNNER.len()] = [
    Tool::Timer.name(),
    Tool::Schedule.name(),
    Tool::Update.name(),
    Tool::List.name(),
    Tool::Cancel.name(),
    Tool::Loop.name(),
    Tool::StopLoop.name(),
    Tool::Watch.name(),
];

pub(crate) fn runner_specs() -> [ToolSpec; RUNNER.len()] {
    RUNNER.map(Tool::spec)
}

impl Tool {
    const fn name(self) -> &'static str {
        match self {
            Self::Timer => "set_timer",
            Self::Schedule => "set_schedule",
            Self::Update => "update_wake",
            Self::List => "list_wakes",
            Self::Cancel => "cancel_wake",
            Self::Loop => "start_loop",
            Self::StopLoop => "stop_loop",
            Self::Watch => "watch",
        }
    }

    fn spec(self) -> ToolSpec {
        let (description, required, properties) = match self {
            Self::Timer => return timer_spec(),
            Self::Schedule => (
                "Schedule a recurring wake using five cron fields and an optional IANA time zone.",
                json!(["label", "cron", "prompt"]),
                json!({
                    "label":{"type":"string"}, "cron":{"type":"string"}, "tz":{"type":"string"},
                    "prompt":{"type":"string"}, "params":{"type":"object"},
                    "until":{"type":"string","format":"date-time"},
                    "max_fires":{"type":"integer","minimum":1,"maximum":u32::MAX}
                }),
            ),
            Self::Update => (
                "Replace an armed wake's prompt, parameters or label.",
                json!(["id"]),
                json!({"id":{"type":"string"},"prompt":{"type":"string"},
                       "params":{"type":"object"},"label":{"type":"string"}}),
            ),
            Self::List => ("List armed wakes and their next times.", json!([]), json!({})),
            Self::Cancel => (
                "Cancel an armed wake by ID.",
                json!(["id"]),
                json!({"id":{"type":"string"}}),
            ),
            Self::Loop => (
                "Repeat a wake in the current voice session until its cap.",
                json!(["label", "every_seconds", "prompt"]),
                loop_properties(),
            ),
            Self::Watch => return watch_spec(),
            Self::StopLoop => (
                "Stop one loop by ID or all loops in the current voice session.",
                json!([]),
                json!({"id":{"type":"string"}}),
            ),
        };
        ToolSpec {
            name: self.name().into(),
            description: description.into(),
            input_schema: json!({"type":"object","additionalProperties":false,"required":required,"properties":properties}),
        }
    }

    async fn call(
        self,
        timers: &Timers,
        args: Value,
        by: ArmedBy,
        run: Option<&Arc<()>>,
    ) -> Result<ToolResult, ToolError> {
        if !args.is_object() {
            return Ok(bad_arguments());
        }
        match self {
            Self::Timer => timers.set_timer(args, by),
            Self::Schedule => timers.schedule(args),
            Self::Update => timers.update(args, run),
            Self::List => timers.list(&args),
            Self::Cancel => timers.cancel(args, by, run),
            Self::Loop => timers.start_loop(args, run).await,
            Self::StopLoop => timers.stop_loop(args, by, run),
            Self::Watch => timers.start_watch(args, run).await,
        }
    }
}

impl Timers {
    pub(crate) fn client_tools(&self) -> [ClientTool; VOICE.len()] {
        VOICE.map(|tool| {
            let timers = self.clone();
            ClientTool::scoped(tool.spec(), move |arguments, run| {
                let timers = timers.clone();
                async move {
                    let args = serde_json::from_str(&arguments).unwrap_or(Value::Null);
                    match tool.call(&timers, args, ArmedBy::Voice, run.as_ref()).await {
                        Ok(result) => result.content.to_string(),
                        Err(error) => json!(error.to_string()).to_string(),
                    }
                }
            })
        })
    }

    pub(crate) async fn runner_tool(
        &self,
        name: &str,
        args: &Value,
        run: Option<&Arc<()>>,
    ) -> Option<Result<ToolResult, ToolError>> {
        let tool = RUNNER.into_iter().find(|tool| tool.name() == name)?;
        Some(tool.call(self, args.clone(), ArmedBy::Runner, run).await)
    }

    fn schedule(&self, args: Value) -> Result<ToolResult, ToolError> {
        let Ok(args) = serde_json::from_value::<ScheduleArgs>(args) else {
            return Ok(bad_arguments());
        };
        let until = args.until.as_deref().and_then(absolute);
        if args.max_fires == Some(0) || (args.until.is_some() && until.is_none()) || !valid_params(args.params.as_ref())
        {
            return Ok(bad_arguments());
        }
        let result = self.change(|cron, now| {
            let expr = CronExpr::parse(&args.cron)?;
            let tz = args
                .tz
                .as_deref()
                .map(TimeZone::get)
                .transpose()
                .map_err(|_| CronError::BadZone)?
                .unwrap_or_else(|| self.0.zone.clone());
            let entry = Entry {
                kind: Kind::Cron {
                    expr,
                    tz: tz.clone(),
                    max_fires: args.max_fires,
                    until,
                },
                scope: Scope::Durable,
                prompt: args.prompt,
                params: args.params,
                label: Some(args.label.clone()),
            };
            let (id, next) = cron.arm_with(
                entry,
                now,
                Arm {
                    at: now,
                    by: ArmedBy::Runner,
                    speak: true,
                },
            )?;
            Ok(success(
                json!({"id":id.0,"label":args.label,"next":local_time(next,&tz),
                "in":spoken_duration(next.duration_since(now).unsigned_abs())}),
            ))
        });
        tool_result(result)
    }

    fn update(&self, args: Value, run: Option<&Arc<()>>) -> Result<ToolResult, ToolError> {
        let Ok(args) = serde_json::from_value::<UpdateArgs>(args) else {
            return Ok(bad_arguments());
        };
        if !valid_params(args.params.as_ref()) {
            return Ok(bad_arguments());
        }
        tool_result(self.modify(|schedule, _, _| {
            self.retire_watches(schedule);
            let id = WakeId(args.id);
            if schedule
                .watches
                .get(&id)
                .is_some_and(|watch| !run.is_some_and(|token| Arc::ptr_eq(&watch.token, token)))
            {
                return Ok(refusal("no_session", "Update this watch from its owning voice call."));
            }
            let edit = EntryEdit {
                prompt: args.prompt,
                params: args.params,
                label: args.label,
            };
            if !schedule.claimed_timers.contains_key(&id) && schedule.cron.update(&id, edit)? {
                Ok(success(json!({"id":id.0})))
            } else {
                Ok(refusal("bad_arguments", "That wake is no longer armed."))
            }
        }))
    }

    fn list(&self, args: &Value) -> Result<ToolResult, ToolError> {
        if !args.as_object().is_some_and(Map::is_empty) {
            return Ok(bad_arguments());
        }
        tool_result(self.modify(|schedule, _, _| {
            self.retire_watches(schedule);
            let wakes: Vec<_> = schedule
                .cron
                .list()
                .into_iter()
                .map(|wake| {
                    json!({
                        "id":wake.id.0, "kind":wake.kind, "label":wake.label.unwrap_or_default(),
                        "next":local_time(wake.next, wake.zone.as_ref().unwrap_or(&self.0.zone)),
                        "state":"armed", "armed_by":wake.armed_by.name()
                    })
                })
                .collect();
            Ok(success(json!({"wakes":wakes})))
        }))
    }

    fn cancel(&self, args: Value, by: ArmedBy, run: Option<&Arc<()>>) -> Result<ToolResult, ToolError> {
        let Ok(args) = serde_json::from_value::<IdArgs>(args) else {
            return Ok(bad_arguments());
        };
        tool_result(self.modify(|schedule, _, now| {
            let id = WakeId(args.id);
            self.retire_loops(schedule, now);
            self.retire_watches(schedule);
            let cancelled = if let Some(watch) = schedule.watches.get(&id) {
                run.is_some_and(|token| Arc::ptr_eq(&watch.token, token)) && {
                    schedule.watches.remove(&id);
                    schedule.cron.cancel(&id)
                }
            } else if schedule.loops.contains_key(&id) {
                !self.stop_matching(schedule, Some(&id), run, stop_reason(by)).is_empty()
            } else {
                schedule.cron.try_cancel(&id, None)?
            };
            if cancelled {
                self.world().timer_due.notify_one();
            }
            Ok(success(json!({"id":id.0,"cancelled":cancelled})))
        }))
    }

    fn stop_loop(&self, args: Value, by: ArmedBy, run: Option<&Arc<()>>) -> Result<ToolResult, ToolError> {
        let Ok(args) = serde_json::from_value::<StopArgs>(args) else {
            return Ok(bad_arguments());
        };
        let id = args.id.map(WakeId);
        tool_result(self.modify(|schedule, _, now| {
            self.retire_loops(schedule, now);
            let stopped: Vec<_> = self
                .stop_matching(schedule, id.as_ref(), run, stop_reason(by))
                .into_iter()
                .map(|id| id.0)
                .collect();
            Ok(success(json!({"stopped":stopped})))
        }))
    }
}

fn stop_reason(by: ArmedBy) -> StopReason {
    match by {
        ArmedBy::Runner => StopReason::Delegate,
        ArmedBy::Voice => StopReason::Voice,
    }
}

fn loop_properties() -> Value {
    json!({
        "label":{"type":"string"}, "every_seconds":{"type":"integer","minimum":5},
        "prompt":{"type":"string"}, "params":{"type":"object"},
        "max_minutes":{"type":"integer","minimum":1,"maximum":30},
        "max_fires":{"type":"integer","minimum":1,"maximum":u32::MAX},
        "until":condition_schema()
    })
}

fn watch_spec() -> ToolSpec {
    ToolSpec {
        name: Tool::Watch.name().into(),
        description:
            "Wake the current voice session once when a file changes, a Cloud task finishes, or the watch expires."
                .into(),
        input_schema: json!({
            "type":"object","additionalProperties":false,"required":["label","on","prompt","timeout_seconds"],
            "properties":{
                "label":{"type":"string"}, "on":condition_schema(),
                "prompt":{"type":"string"}, "params":{"type":"object"},
                "timeout_seconds":{"type":"integer","minimum":MIN_TIMEOUT,"maximum":MAX_TIMEOUT},
                "speak":{"type":"boolean","default":true}
            }
        }),
    }
}

fn condition_schema() -> Value {
    json!({"oneOf":[
        {"type":"object","additionalProperties":false,"required":["source","path","change"],
         "properties":{"source":{"const":"file"},"path":{"type":"string"},
                       "change":{"enum":["created","modified","removed"]}}},
        {"type":"object","additionalProperties":false,"required":["source","task_id"],
         "properties":{"source":{"const":"cloud_task"},"task_id":{"type":"string"}}},
        {"type":"object","additionalProperties":false,"required":["source","route","attribute"],
         "properties":{"source":{"const":"portos"},"route":{"type":"string"},
                       "attribute":{"type":"string"},"equals":{}}},
        {"type":"object","additionalProperties":false,"required":["source","route","event"],
         "properties":{"source":{"const":"portos"},"route":{"type":"string"},"event":{"type":"string"}}},
        {"type":"object","additionalProperties":false,"required":["source","state"],
         "properties":{"source":{"const":"presence"},"state":{"enum":["present","arrived","left","looking"]},
                       "min_absent_seconds":{"type":"integer","minimum":0,"default":30}}}
    ]})
}

pub(super) fn tool_result(result: Result<ToolResult, CronError>) -> Result<ToolResult, ToolError> {
    match result {
        Ok(result) => Ok(result),
        Err(CronError::InPast) => Ok(refusal("in_past", "There is no future time in that range.")),
        Err(CronError::TooMany) => Ok(refusal("too_many", "There are already too many wakes armed.")),
        Err(CronError::PeriodTooShort) => Ok(refusal("period_too_short", "Use a longer period.")),
        Err(CronError::BadExpr(reason)) => Ok(refusal("bad_cron", &reason)),
        Err(CronError::BadZone) => Ok(refusal("bad_zone", "Choose a valid time zone such as Europe/London.")),
        Err(CronError::Unavailable) => Ok(refusal(
            "unavailable",
            "Timers and calendar schedules are available here.",
        )),
        Err(CronError::Stale) => Ok(refusal("bad_arguments", "That wake changed. Refresh it and try again.")),
        Err(CronError::Store) => Err(ToolError::Server("The wake store could not be accessed.".into())),
    }
}

pub(super) fn success(content: Value) -> ToolResult {
    ToolResult {
        content,
        is_error: false,
    }
}

pub(super) fn bad_arguments() -> ToolResult {
    refusal("bad_arguments", "Check the wake arguments and try again.")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScheduleArgs {
    label: String,
    cron: String,
    prompt: String,
    #[serde(default, deserialize_with = "present")]
    tz: Option<String>,
    #[serde(default, deserialize_with = "present")]
    params: Option<Map<String, Value>>,
    #[serde(default, deserialize_with = "present")]
    until: Option<String>,
    #[serde(default, deserialize_with = "present")]
    max_fires: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateArgs {
    id: String,
    #[serde(default, deserialize_with = "present")]
    prompt: Option<String>,
    #[serde(default, deserialize_with = "present")]
    params: Option<Map<String, Value>>,
    #[serde(default, deserialize_with = "present")]
    label: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IdArgs {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StopArgs {
    #[serde(default, deserialize_with = "present")]
    id: Option<String>,
}
