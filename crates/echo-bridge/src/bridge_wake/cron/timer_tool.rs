use super::{Timers, local_time};
use echo_agent_api::{ToolError, ToolResult, ToolSpec};
use echo_svc_cron::{Arm, ArmedBy, Entry, Kind, Scope};
use jiff::Timestamp;
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};
use std::time::Duration;

pub(super) fn timer_spec() -> ToolSpec {
    ToolSpec {
        name: "set_timer".into(),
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
    pub(super) fn set_timer(&self, arguments: Value, by: ArmedBy) -> Result<ToolResult, ToolError> {
        let Some(args) = serde_json::from_value::<TimerArgs>(arguments)
            .ok()
            .filter(TimerArgs::valid)
        else {
            return Ok(refusal("bad_arguments", "Give either a time or a duration."));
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
            let (id, _) = cron.arm_with(entry, now, arm)?;
            let content = json!({
                "id": id.0, "label": label, "due": local_time(at, &self.0.zone),
                "in": spoken_duration(at.duration_since(now).unsigned_abs())
            });
            Ok(ToolResult {
                content,
                is_error: false,
            })
        });
        super::management::tool_result(result)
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
        (self.in_seconds.is_some() != self.at.is_some()) && valid_params(self.params.as_ref())
    }

    fn deadline(&self, now: Timestamp) -> Option<Timestamp> {
        match (self.in_seconds, self.at.as_deref()) {
            (Some(seconds), None) if seconds > 0 => now.checked_add(Duration::from_secs(seconds)).ok(),
            (None, Some(at)) => absolute(at),
            _ => None,
        }
    }
}

pub(super) fn valid_params(params: Option<&Map<String, Value>>) -> bool {
    params.is_none_or(|params| {
        !params.contains_key("fired") && serde_json::to_vec(params).is_ok_and(|bytes| bytes.len() <= 8192)
    })
}

pub(super) fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

pub(super) fn absolute(at: &str) -> Option<Timestamp> {
    // Jiff also accepts ISO forms outside the tool's RFC 3339 schema.
    let [
        _,
        _,
        _,
        _,
        b'-',
        _,
        _,
        b'-',
        _,
        _,
        b'T' | b't',
        _,
        _,
        b':',
        _,
        _,
        b':',
        _,
        _,
        offset @ ..,
    ] = at.as_bytes()
    else {
        return None;
    };
    let suffix = if let [b'.', digits @ ..] = offset {
        let count = digits.iter().take_while(|byte| byte.is_ascii_digit()).count();
        digits.get(count..).filter(|_| count > 0)?
    } else {
        offset
    };
    if !matches!(
        suffix,
        [b'Z' | b'z'] | [b'+' | b'-', b'0'..=b'9', b'0'..=b'9', b':', b'0'..=b'9', b'0'..=b'9']
    ) {
        return None;
    }
    at.parse().ok()
}

pub(super) fn refusal(code: &str, reason: &str) -> ToolResult {
    ToolResult {
        content: json!({"error":code,"reason":reason}),
        is_error: true,
    }
}

pub(super) fn spoken_duration(duration: Duration) -> String {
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
