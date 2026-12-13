//! The server events a Live voice attempt sent on the call's data channel,
//! counted by type when the attempt ends (`call.voice_events`), and how evenly
//! the uplink reached it (`call.voice_uplink`). Codex drops
//! the GPT-Live events it does not parse, and a voice can stay silent while
//! it acts on the request instead of speaking (dev.69 to dev.71: six of seven
//! runs of one prompt). Such a voice shows only here. Only event type names
//! are kept, never their content, and for the session, error and rate-limit
//! events the field names of the newest of each type with their numbers
//! (`fields`): whether a mute voice was told of a quota or a limit. The peer
//! holds the newest [`echo_media::RECEIVED_EVENTS`].
use super::super::super::MediaCall;
use echo_media::{EventChannel, MediaPeer};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeMap,
    sync::atomic::Ordering,
    task::{Context, Poll, Waker},
};
use tokio::io::{AsyncRead, AsyncWrite};

/// Distinct type names kept; any further type counts as `other`.
const MAX_TYPES: usize = 32;
/// Field paths kept per event type, and the deepest path followed.
const MAX_FIELDS: usize = 48;
const MAX_DEPTH: usize = 4;

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: MediaPeer> MediaCall<'_, R, W, P> {
    /// The call is closing: trace the voice's received levels and events.
    pub(in crate::bridge_codex) fn voice_ended(&mut self) {
        let _ = self.call.rx_levels();
        self.note_voice_events();
    }

    /// Trace the event types the current agent-first voice attempt sent.
    pub(in crate::bridge_codex) fn note_voice_events(&mut self) {
        let first = &self.call.agent_first;
        if first.answered.is_none() || self.call.protocol() != echo_config::LiveProtocol::Live {
            return;
        }
        let attempt = first.attempt();
        self.note_voice_uplink(attempt);
        let early = std::mem::take(&mut self.call.agent_first.early);
        let Some(events) = self.peer.events() else { return };
        let (types, shapes) = drain(early, events.as_ref());
        let fields = json!({"attempt": attempt, "types": types, "fields": shapes});
        if self.call.note("call.voice_events", fields).is_err() {
            self.trace_failed.store(true, Ordering::Release);
        }
    }

    /// Trace how evenly the uplink reached the voice `attempt`, from its first
    /// frame until its first sound or its end, once per attempt
    /// (`call_realtime::pacing`).
    pub(in crate::bridge_codex) fn note_voice_uplink(&mut self, attempt: u8) {
        let first = &mut self.call.agent_first;
        if first.answered.is_none() || attempt <= first.uplink_noted {
            return;
        }
        first.uplink_noted = attempt;
        let mut fields = self.realtime.take_pacing();
        fields["attempt"] = attempt.into();
        if self.call.note("call.voice_uplink", fields).is_err() {
            self.trace_failed.store(true, Ordering::Release);
        }
    }
}

/// Take every event already received, counting each by its `type`, with the
/// field shape of the newest session, error and rate-limit event of each type.
fn drain(
    early: Vec<String>,
    events: &dyn EventChannel,
) -> (BTreeMap<String, u32>, BTreeMap<String, Map<String, Value>>) {
    let mut context = Context::from_waker(Waker::noop());
    let mut types = BTreeMap::new();
    let mut shapes = BTreeMap::new();
    let mut early = early.into_iter();
    loop {
        let event = match early.next() {
            Some(event) => event,
            None => match events.recv_event().as_mut().poll(&mut context) {
                Poll::Ready(Some(event)) => event,
                _ => break,
            },
        };
        let event = serde_json::from_str::<Value>(&event).unwrap_or_default();
        let name = event["type"]
            .as_str()
            .filter(|name| plain(name))
            .map(str::to_owned)
            .filter(|name| types.len() < MAX_TYPES || types.contains_key(name))
            .unwrap_or_else(|| "other".to_owned());
        if name.starts_with("session.") || name.contains("error") || name.contains("rate_limit") {
            let mut shape = Map::new();
            shape_of(&event, "", 0, &mut shape);
            shapes.insert(name.clone(), shape);
        }
        *types.entry(name).or_insert(0_u32) += 1;
    }
    (types, shapes)
}

/// Each field's path, with its number or `null` for any other value: names
/// and numbers only, never text.
fn shape_of(value: &Value, path: &str, depth: usize, shape: &mut Map<String, Value>) {
    match value {
        Value::Object(fields) if depth < MAX_DEPTH => {
            for (key, field) in fields {
                let path = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                if shape.len() < MAX_FIELDS && plain_key(key) {
                    shape_of(field, &path, depth + 1, shape);
                }
            }
        }
        Value::Number(number) => drop(shape.insert(path.to_owned(), number.clone().into())),
        _ if !path.is_empty() => drop(shape.insert(path.to_owned(), Value::Null)),
        _ => {}
    }
}

/// A field name: lower-case words, digits and `_`, as a server's schema has.
fn plain_key(key: &str) -> bool {
    (1..=40).contains(&key.len())
        && key
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// An event type name: lower-case words joined by `.` or `_`.
fn plain(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || b"._".contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge_codex::fixture::Received;

    #[test]
    fn only_type_names_are_counted_and_their_number_is_bounded() {
        let mut sent = vec![
            r#"{"type":"response.created","text":"private words"}"#.to_owned(),
            r#"{"type":"response.created"}"#.to_owned(),
            r#"{"type":"Some Spoken Text"}"#.to_owned(),
            "not json".to_owned(),
        ];
        // Forty distinct kinds: kind_aa, kind_ab, ...
        let kind = |n: u8| {
            format!(
                r#"{{"type":"kind_{}{}"}}"#,
                char::from(b'a' + n / 26),
                char::from(b'a' + n % 26)
            )
        };
        sent.extend((0..40).map(kind));
        let channel = Received(std::sync::Mutex::new(sent.into()));
        let (types, shapes) = drain(&channel);
        assert_eq!(types["response.created"], 2);
        assert!(shapes.is_empty());
        // The two unplain events open `other`; it and response.created leave
        // room for 30 kinds, and the last ten count as `other` too.
        assert_eq!(types.len(), MAX_TYPES);
        assert_eq!(types["other"], 2 + 10);
        assert!(
            types
                .keys()
                .all(|name| !name.contains("private") && !name.contains("Spoken"))
        );
        assert!(channel.0.lock().unwrap().is_empty());
    }

    /// A session event's field names and numbers are kept, its text never.
    #[test]
    fn session_events_keep_field_names_and_numbers_only() {
        let sent = [
            r#"{"type":"session.usage.updated","usage":{"input_tokens":5}}"#,
            r#"{"type":"session.usage.updated","usage":{"input_tokens":7,"note":"private words"},"Spoken Key":1}"#,
            r#"{"type":"turn.delta","tokens":3}"#,
        ];
        let channel = Received(std::sync::Mutex::new(sent.map(str::to_owned).into()));
        let (_, shapes) = drain(&channel);
        let expected = json!({"session.usage.updated": {"type": null, "usage.input_tokens": 7, "usage.note": null}});
        assert_eq!(serde_json::to_value(shapes).unwrap(), expected);
    }
}
