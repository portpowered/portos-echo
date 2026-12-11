use super::{ArmedBy, Timers, local_time};
use crate::bridge_codex::ClientTool;
use echo_agent_api::{ToolError, ToolResult, ToolSpec};
use echo_svc_cron::{Arm, CronError, Entry, Kind, Scope};
use jiff::Timestamp;
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};
use std::time::Duration;

pub(crate) const SET_TIMER: &str = "set_timer";

pub(crate) fn timer_spec() -> ToolSpec {
    ToolSpec {
        name: SET_TIMER.into(),
        description: "Set a timer that wakes the Echo at a given time or after a duration.".into(),
        input_schema: json!({
            "type": "object", "additionalProperties": false, "required": ["label"],
            "oneOf": [{"required": ["in_seconds"]}, {"required": ["at"]}],
            "properties": {
                "label": {"type": "string"},
                "in_seconds": {"type": "integer", "minimum": 1},
                "at": {"type": "string", "format": "date-time"},
                "prompt": {"type": "string"},
                "params": {"type": "object"},
                "speak": {"type": "boolean", "default": true}
            }
        }),
    }
}

impl Timers {
    pub(crate) fn client_tool(&self) -> ClientTool {
        let timers = self.clone();
        ClientTool::new(timer_spec(), move |arguments: String| {
            let timers = timers.clone();
            async move {
                let args = serde_json::from_str(&arguments).unwrap_or(Value::Null);
                match timers.set_timer(args, ArmedBy::Voice) {
                    Ok(result) => result.content.to_string(),
                    Err(error) => json!(error.to_string()).to_string(),
                }
            }
        })
    }

    pub(crate) fn runner_timer(&self, arguments: Value) -> Result<ToolResult, ToolError> {
        self.set_timer(arguments, ArmedBy::Runner)
    }

    fn set_timer(&self, arguments: Value, by: ArmedBy) -> Result<ToolResult, ToolError> {
        let Some(args) = serde_json::from_value::<TimerArgs>(arguments)
            .ok()
            .filter(TimerArgs::valid)
        else {
            return Ok(refusal(
                "bad_arguments",
                "Give a label and either a time or a duration.",
            ));
        };
        let result = self.change(|cron, now| {
            let Some(at) = args.deadline(now) else {
                return Ok(refusal(
                    "bad_arguments",
                    "Give either a valid time or a positive duration.",
                ));
            };
            let arm = Arm {
                at: now,
                by,
                speak: args.speak.unwrap_or(true),
            };
            let label = args.label;
            let entry = Entry {
                kind: Kind::At(at),
                scope: Scope::Durable,
                prompt: args.prompt.unwrap_or_else(|| format!("Timer \"{label}\" is done.")),
                params: args.params,
                label: Some(label.clone()),
            };
            let id = cron.arm_with(entry, now, arm)?;
            let content = json!({
                "id": id.0, "label": label, "due": local_time(at, &self.0.zone),
                "in": spoken_duration(at.duration_since(now).unsigned_abs())
            });
            Ok(ToolResult {
                content,
                is_error: false,
            })
        });
        match result {
            Ok(result) => Ok(result),
            Err(CronError::InPast) => Ok(refusal("in_past", "That time has already passed.")),
            Err(CronError::TooMany) => Ok(refusal("too_many", "There are already too many timers armed.")),
            Err(_) => Err(ToolError::Server("The timer could not be saved.".into())),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TimerArgs {
    label: String,
    #[serde(default, deserialize_with = "present")]
    in_seconds: Option<u64>,
    #[serde(default, deserialize_with = "present")]
    at: Option<String>,
    #[serde(default, deserialize_with = "present")]
    prompt: Option<String>,
    #[serde(default, deserialize_with = "present")]
    params: Option<Map<String, Value>>,
    #[serde(default, deserialize_with = "present")]
    speak: Option<bool>,
}

impl TimerArgs {
    fn valid(&self) -> bool {
        (self.in_seconds.is_some() != self.at.is_some())
            && self.params.as_ref().is_none_or(|params| {
                !params.contains_key("fired") && serde_json::to_vec(params).is_ok_and(|bytes| bytes.len() <= 8192)
            })
    }

    fn deadline(&self, now: Timestamp) -> Option<Timestamp> {
        match (self.in_seconds, self.at.as_deref()) {
            (Some(seconds), None) if seconds > 0 => now.checked_add(Duration::from_secs(seconds)).ok(),
            (None, Some(at)) => absolute(at),
            _ => None,
        }
    }
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

fn absolute(at: &str) -> Option<Timestamp> {
    let bytes = at.as_bytes();
    // Jiff also accepts ISO forms without seconds and zone annotations.
    if bytes.len() < 20 || !matches!(bytes[10], b'T' | b't') || bytes[16] != b':' || at.contains(['[', ']']) {
        return None;
    }
    at.parse().ok()
}

fn refusal(code: &str, reason: &str) -> ToolResult {
    ToolResult {
        content: json!({"error":code,"reason":reason}),
        is_error: true,
    }
}

fn spoken_duration(duration: Duration) -> String {
    let mut seconds = duration
        .as_secs()
        .saturating_add(u64::from(duration.subsec_nanos() != 0));
    let mut words = Vec::new();
    for (unit, divisor) in [("d", 86_400), ("h", 3600), ("min", 60), ("s", 1)] {
        let count = seconds / divisor;
        seconds %= divisor;
        if count != 0 {
            words.push(format!("{count} {unit}"));
        }
        if words.len() == 2 {
            break;
        }
    }
    words.join(" ")
}
