//! The generic route messages the fake Port OS records, projected back to the
//! bridge's one report shape so the T3 witnesses read a single form.
use super::DEVICE;
use serde_json::{Value, json};

/// The bridge's report a generic route message carries, in the report's own
/// shape (`requestId`, `sampledAtMs`, `speaker`, `assistant`, `expression`,
/// `sessionEnded` and one reply), so witnesses read one form: the inverse of
/// `wire::message`. A declaration carries none and projects to `{}`.
pub(in crate::bridge_endpoint) fn projected(body: &Value) -> Value {
    let mut report = serde_json::Map::new();
    if let Some(token) = body["context"]["correlationToken"].as_str() {
        report.insert("requestId".into(), json!(token));
    }
    let payload = &body["payload"];
    let mut sampled = payload["timeOfSample"].as_str();
    let reply = match body["header"]["name"].as_str().unwrap_or_default() {
        "attribute-report" => {
            sampled = attributes(payload, &mut report);
            None
        }
        "session-ended" => Some(("sessionEnded", payload.clone())),
        "error-dispatch" => Some(("error", dispatched(&payload["error"]))),
        "get-snapshot-response" => {
            let image = &payload["image"];
            let snapshot = json!({"width":image["width"],"height":image["height"],"data":image["data"]});
            Some(("snapshot", snapshot))
        }
        "start-session-response" => Some(("startSession", payload.clone())),
        "end-session-response" => Some(("endSession", payload.clone())),
        "get-surface-response" => Some(("surface", payload.clone())),
        "get-components-response" => Some(("components", payload.clone())),
        _ => None,
    };
    if let Some((name, value)) = reply {
        report.insert(name.into(), value);
    }
    if let Some(ms) = sampled.and_then(epoch_ms) {
        report.insert("sampledAtMs".into(), json!(ms));
    }
    Value::Object(report)
}

/// An attribute report's speaker, assistant and expression claims; returns
/// their sample time.
fn attributes<'a>(payload: &'a Value, report: &mut serde_json::Map<String, Value>) -> Option<&'a str> {
    let (mut speaker, mut assistant) = (serde_json::Map::new(), serde_json::Map::new());
    let mut sampled = None;
    let attributes = payload["items"][0]["attributes"].as_array().into_iter().flatten();
    for attribute in attributes {
        let namespace = attribute["namespace"].as_str().unwrap_or_default();
        let interface = namespace
            .strip_prefix(echo_contracts::endpoint::CAPABILITY_PREFIX)
            .unwrap_or_default();
        let value = attribute["value"]["value"].clone();
        sampled = sampled.or_else(|| attribute["sampledAt"].as_str());
        let (claim, name, value) = match (interface, attribute["name"].as_str().unwrap_or_default()) {
            ("speaker", name @ ("volume" | "muted")) => (&mut speaker, name, value),
            ("assistant-session", "state") => (&mut assistant, "state", value),
            ("assistant-session", "session-id") => (&mut assistant, "sessionId", value),
            ("assistant-session", "origin") => (&mut assistant, "origin", value),
            ("facial-expression", "expression") => (&mut *report, "expression", json!({"value":value})),
            _ => continue,
        };
        claim.insert(name.into(), value);
    }
    for (name, claim) in [("speaker", speaker), ("assistant", assistant)] {
        if !claim.is_empty() {
            report.insert(name.into(), Value::Object(claim));
        }
    }
    sampled
}

/// A dispatch error as the bridge refused: its code, and the session id and
/// origin of a `BUSY` or the field pointer its message names.
fn dispatched(error: &Value) -> Value {
    let mut refused = json!({"code":error["code"]});
    let message = error["message"].as_str().unwrap_or_default();
    if let Some(session) = message.strip_prefix("sessionId=") {
        let (id, origin) = session.split_once(" origin=").unwrap_or((session, ""));
        refused["sessionId"] = json!(id);
        refused["origin"] = json!(origin);
    } else if message.starts_with('/') {
        refused["field"] = json!(message);
    }
    refused
}

/// Milliseconds since the epoch of an RFC 3339 UTC time with milliseconds,
/// as `wire::rfc3339` writes it.
fn epoch_ms(stamp: &str) -> Option<i64> {
    let number = |range: std::ops::Range<usize>| -> Option<i64> { stamp.get(range)?.parse().ok() };
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let seconds = (number(11..13)? * 60 + number(14..16)?) * 60 + number(17..19)?;
    // Days from the civil date (proleptic Gregorian), March-based years.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    Some((days * 86_400 + seconds) * 1000 + number(20..23)?)
}

#[test]
fn a_generic_message_projects_back_to_the_bridge_report() {
    use echo_contracts::endpoint::{AssistantReport, AssistantState, Report, SpeakerReport, wire};
    let report = Report {
        sampled_at_ms: Some(951_825_600_125),
        speaker: Some(SpeakerReport {
            volume: 35,
            muted: true,
        }),
        assistant: Some(AssistantReport::new(AssistantState::Idle, None)),
        request_id: Some("volume".into()),
        ..Report::default()
    };
    let body = serde_json::to_value(wire::message(DEVICE, &report)).unwrap();
    assert_eq!(projected(&body), serde_json::to_value(&report).unwrap());
    let origin = echo_contracts::endpoint::SessionOrigin::Wake;
    let busy = Report::reply("busy", echo_contracts::endpoint::Reply::busy("s-1", origin));
    let body = serde_json::to_value(wire::message(DEVICE, &busy)).unwrap();
    assert_eq!(projected(&body), serde_json::to_value(&busy).unwrap());
}
