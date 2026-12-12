//! The server events a Live voice attempt sent on the call's data channel,
//! counted by type when the attempt ends (`call.voice_events`), and how evenly
//! the uplink reached it (`call.voice_uplink`). Codex drops
//! the GPT-Live events it does not parse, and a voice can stay silent while
//! it acts on the request instead of speaking (dev.69 to dev.71: six of seven
//! runs of one prompt). Such a voice shows only here. Only event type names
//! are kept, never their content; the peer holds the newest
//! [`echo_media::RECEIVED_EVENTS`].
use super::super::super::MediaCall;
use echo_media::{EventChannel, MediaPeer};
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::atomic::Ordering,
    task::{Context, Poll, Waker},
};
use tokio::io::{AsyncRead, AsyncWrite};

/// Distinct type names kept; any further type counts as `other`.
const MAX_TYPES: usize = 32;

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
        let Some(events) = self.peer.events() else { return };
        let fields = json!({"attempt": attempt, "types": drain(events.as_ref())});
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

/// Take every event already received, counting each by its `type`.
fn drain(events: &dyn EventChannel) -> BTreeMap<String, u32> {
    let mut context = Context::from_waker(Waker::noop());
    let mut types = BTreeMap::new();
    while let Poll::Ready(Some(event)) = events.recv_event().as_mut().poll(&mut context) {
        let name = serde_json::from_str::<serde_json::Value>(&event)
            .ok()
            .and_then(|event| event["type"].as_str().filter(|name| plain(name)).map(str::to_owned))
            .filter(|name| types.len() < MAX_TYPES || types.contains_key(name))
            .unwrap_or_else(|| "other".to_owned());
        *types.entry(name).or_insert(0_u32) += 1;
    }
    types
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
        let types = drain(&channel);
        assert_eq!(types["response.created"], 2);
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
}
