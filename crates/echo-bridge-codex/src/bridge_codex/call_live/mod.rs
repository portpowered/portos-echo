//! A Live API (`live_api`) call's own `oai-events` server events. The API
//! sends transcript deltas and the session's end, and nothing that says a turn
//! is over: no speech start or stop, no finished transcript, no end of the
//! reply's audio. This reader makes the call's events from what there is:
//! - The user's speech is `session.input_transcript.delta`. Each one goes on as
//!   a user transcript delta, and a pause of [`USER_PAUSE`] ends the turn with
//!   its whole transcript. The session's reducer reads a user's words over a
//!   reply as a barge, once per turn, and the words of the question itself as
//!   none, however late they come. So no speech start is made up here: that
//!   would cut the very reply the words asked for.
//! - The reply is `session.output_transcript.delta`. It ends (`ReplyDone`) once
//!   its words and its audible sound have both been quiet for [`REPLY_QUIET`],
//!   and at the latest [`MAX_HOLD`] after its last word.
//! - `session.closed` ends the call as a failure does, except the close Codex
//!   itself asked for. Its reason and an `error` event's code are traced, never
//!   their text.
//!
//! Codex relays the same transcripts from its sideband. The first of the two to
//! bring a word is the call's source; the other's are dropped, so no word comes
//! twice, and the sideband takes over when the channel ends. Codex's "done"
//! transcripts are always dropped: the reader ends the turns itself.
//!
//! The API's `error` events do not all end a session, and `OpenAI` does not say
//! how one ends for lack of quota. A quota code ends the call here, with
//! [`QUOTA`] as its error.
use super::{Event, MediaCall};
use crate::Error;
use echo_bridge_world::bridge_presentation::QUOTA;
use echo_media::MediaPeer;
use serde_json::{Value, json};
use std::{collections::VecDeque, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::Instant,
};

/// The user's turn is over after this long without another word of it.
pub(super) const USER_PAUSE: Duration = Duration::from_secs(1);
/// The reply is over after this long without a word or an audible frame: longer
/// than the breath between two sentences.
pub(super) const REPLY_QUIET: Duration = Duration::from_millis(800);
/// How long a reply's words wait for its first sound.
pub(super) const SOUND_WAIT: Duration = Duration::from_secs(2);
/// The longest sound alone keeps a reply open after its last word. The words
/// may run well ahead of the voice, so it covers a long answer, and it only
/// bounds a downlink that never goes quiet.
pub(super) const MAX_HOLD: Duration = Duration::from_secs(60);
/// The most text kept of one turn; more is still passed on as deltas.
const MAX_TEXT: usize = 32_768;
/// The most trace rows one call's server errors make.
const MAX_NOTES: usize = 16;

/// Where the call's transcripts come from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Channel,
    Sideband,
}

/// One turn's words so far.
struct Turn {
    text: String,
    opened: Instant,
    last: Instant,
}

impl Turn {
    /// Add `delta` to the open turn, or open one with it.
    fn add(turn: &mut Option<Self>, delta: &str, now: Instant) {
        let turn = turn.get_or_insert_with(|| Self {
            text: String::new(),
            opened: now,
            last: now,
        });
        turn.last = now;
        if turn.text.len() + delta.len() <= MAX_TEXT {
            turn.text.push_str(delta);
        }
    }
}

#[derive(Default)]
pub(super) struct Live {
    source: Option<Source>,
    user: Option<Turn>,
    reply: Option<Turn>,
    /// The open reply was cut: its end comes before any further word.
    cut: bool,
    /// When the downlink last held sound.
    sound: Option<Instant>,
    /// `OpenAI` refused the session for lack of quota.
    quota: bool,
    /// Trace rows for the call to write, and how many it was given.
    notes: Vec<(&'static str, Value)>,
    noted: usize,
}

impl Live {
    /// When the user's turn or the reply is next over.
    pub(super) fn due(&self) -> Option<Instant> {
        [self.user_end(), self.reply_end()].into_iter().flatten().min()
    }

    fn user_end(&self) -> Option<Instant> {
        self.user.as_ref().map(|turn| turn.last + USER_PAUSE)
    }

    fn reply_end(&self) -> Option<Instant> {
        let reply = self.reply.as_ref()?;
        // A short reply's sound may be over before its words arrive.
        let heard = self.sound.filter(|at| *at + REPLY_QUIET >= reply.opened);
        let end = heard.map_or(reply.last + SOUND_WAIT, |at| at.max(reply.last) + REPLY_QUIET);
        Some(end.min(reply.last + MAX_HOLD))
    }

    /// The ends that are due, the user's first.
    pub(super) fn release_due(&mut self, now: Instant) -> VecDeque<Event> {
        let user = self.user_end().is_some_and(|end| end <= now);
        let reply = self.reply_end().is_some_and(|end| end <= now);
        self.end(user, reply)
    }

    fn end(&mut self, user: bool, reply: bool) -> VecDeque<Event> {
        let user = self.user.take_if(|_| user).map(|turn| Event::Transcript {
            role: "user".into(),
            text: turn.text,
            done: true,
        });
        let reply = self
            .reply
            .take_if(|_| reply)
            .map(|turn| Event::ReplyDone { text: turn.text });
        user.into_iter().chain(reply).collect()
    }

    /// The user cut the open reply.
    pub(super) fn cut(&mut self) {
        self.cut = self.reply.is_some();
    }

    /// The downlink held sound at `now`.
    pub(super) fn sounded(&mut self, now: Instant) {
        self.sound = Some(now);
    }

    /// One server event, parsed.
    pub(super) fn server_event(&mut self, event: &Value, now: Instant) -> VecDeque<Event> {
        let words = |role| (role, event["delta"].as_str().unwrap_or_default());
        match event["type"].as_str() {
            Some("session.input_transcript.delta") => self.words(Source::Channel, words("user"), now),
            Some("session.output_transcript.delta") => self.words(Source::Channel, words("assistant"), now),
            Some("session.closed") => self.session_closed(event["reason"].as_str().unwrap_or_default()),
            Some("error") => self.server_error(&event["error"]),
            _ => VecDeque::new(),
        }
    }

    /// The channel ended: the sideband may still bring the transcripts.
    pub(super) fn channel_ended(&mut self) {
        self.source = self.source.filter(|source| *source == Source::Sideband);
    }

    /// One of Codex's events: its transcripts only while it is their source.
    pub(super) fn control(&mut self, event: Event, now: Instant) -> VecDeque<Event> {
        match event {
            Event::Transcript { done: true, .. } | Event::ReplyDone { .. } => VecDeque::new(),
            Event::Transcript { role, text, .. } => self.words(Source::Sideband, (&role, &text), now),
            Event::Closed => self.closed(),
            event => VecDeque::from([event]),
        }
    }

    fn words(&mut self, source: Source, (role, delta): (&str, &str), now: Instant) -> VecDeque<Event> {
        if delta.is_empty() || *self.source.get_or_insert(source) != source {
            return VecDeque::new();
        }
        // A turn whose end is due ends before the next one's words.
        let mut out = self.release_due(now);
        let turn = if role == "assistant" {
            if std::mem::take(&mut self.cut) {
                out.extend(self.end(false, true));
            }
            &mut self.reply
        } else {
            &mut self.user
        };
        Turn::add(turn, delta, now);
        out.push_back(Event::Transcript {
            role: role.into(),
            text: delta.into(),
            done: false,
        });
        out
    }

    /// The call is over: the open turns end first, so what was said is kept.
    fn closed(&mut self) -> VecDeque<Event> {
        let mut out = self.end(true, true);
        out.push_back(Event::Closed);
        out
    }

    fn session_closed(&mut self, reason: &str) -> VecDeque<Event> {
        // Codex asked for this one, and reports it itself.
        if reason == "close_requested" {
            return VecDeque::new();
        }
        self.quota |= quota_refusal(reason);
        self.note("call.live_closed", json!({"reason": name(reason)}));
        self.closed()
    }

    fn server_error(&mut self, error: &Value) -> VecDeque<Event> {
        let field = |key: &str| error[key].as_str().unwrap_or_default();
        self.note(
            "call.live_error",
            json!({"code": name(field("code")), "type": name(field("type"))}),
        );
        if !["code", "type", "message"].iter().any(|key| quota_refusal(field(key))) {
            return VecDeque::new();
        }
        self.quota = true;
        self.closed()
    }

    fn note(&mut self, event: &'static str, fields: Value) {
        if self.noted < MAX_NOTES {
            self.noted += 1;
            self.notes.push((event, fields));
        }
    }
}

/// A server's code or reason as the trace may hold it: a short lower-case name,
/// never free text.
fn name(text: &str) -> &str {
    let plain = (1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"._".contains(&byte));
    if plain { text } else { "other" }
}

/// Whether `OpenAI`'s error says the key's project has no quota or billing left.
/// The Live API documents no code for it; these are the API's general ones.
pub(super) fn quota_refusal(error: &str) -> bool {
    [
        "insufficient_quota",
        "billing_hard_limit_reached",
        "billing_not_active",
        "exceeded your current quota",
    ]
    .iter()
    .any(|sign| error.contains(sign))
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: MediaPeer> MediaCall<'_, R, W, P> {
    /// Trace what the server said about the session (`call.live_closed`,
    /// `call.live_error`).
    pub(super) fn live_notes(&mut self) -> Result<(), Error> {
        for (event, fields) in self.realtime.live.iter_mut().flat_map(|live| live.notes.drain(..)) {
            if let Some(trace) = &mut self.trace {
                trace.record(event, None, fields)?;
            }
        }
        Ok(())
    }

    /// The error a closed call ends with, when its server refused it for quota.
    pub(super) fn refusal(&self) -> Option<Error> {
        let quota = self.realtime.live.as_ref().is_some_and(|live| live.quota);
        quota.then_some(QUOTA)
    }
}

#[cfg(test)]
mod tests;
