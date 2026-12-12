use super::Wake;
use echo_svc_cron::Due;
use jiff::tz::TimeZone;
use serde_json::{Map, Value};

pub(super) fn scheduled_text(due: &Due, zone: &TimeZone) -> String {
    let label = due.label.as_deref().unwrap_or_default();
    let armed = due.arm.at.to_zoned(zone.clone());
    let fired = due.fired_at.to_zoned(zone.clone());
    let set = super::cron::local_time(due.arm.at, zone);
    format!(
        "[Wake {} · {} \"{label}\" · fired {} · armed {} by the {}]\n{}\n(set {set}, label {label})",
        due.id.0,
        due.kind,
        fired.strftime("%H:%M"),
        armed.strftime("%H:%M"),
        due.arm.by.name(),
        due.prompt,
    )
}

pub(super) fn wake_params(mut params: Option<Map<String, Value>>, facts: Option<Value>) -> Option<Map<String, Value>> {
    if let Some(facts) = facts {
        params.get_or_insert_with(Map::new).insert("fired".into(), facts);
    }
    params
}

#[must_use]
pub fn wake_text(wake: &Wake) -> String {
    opening_text(&wake.text, wake.params.as_ref(), "")
}

pub(super) fn opening_text(text: &str, params: Option<&Map<String, Value>>, summary: &str) -> String {
    let text = if summary.is_empty() {
        text.to_owned()
    } else {
        format!("{text}\n\nStill armed:\n{summary}")
    };
    match params {
        Some(params) => format!(
            "{}\n\nParameters (for you, never read aloud):\n```json\n{:#}\n```",
            text,
            serde_json::Value::Object(params.clone())
        ),
        None => text,
    }
}
