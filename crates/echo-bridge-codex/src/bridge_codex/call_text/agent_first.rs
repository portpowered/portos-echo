//! A GPT-Live (v3) text start runs its agent turn before the voice joins.
//!
//! Measured on the Echo (#591): a typed request that needs a tool, opened as
//! the user's item of the Live history, gets no voice turn and no delegation,
//! and the run ends `no_response`; text appended later is not spoken. The
//! voice does speak a finished answer given in its history at call creation.
//! So the bridge holds the realtime start, runs the text as an ordinary Codex
//! turn on the call's thread (tools served as on any call), and then starts
//! the voice with the text and the agent's answer, which it speaks as the
//! one reply. The trace counts the answer's characters and shape and never
//! holds the text. A voice that stays silent is started once more
//! (`voice_retry`).
use super::super::{Call, Options, Phase, rpc_error};
use crate::Error;
use echo_codex::{codex_protocol::RequestId, codex_rpc::RpcError};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::Instant,
};

#[path = "agent_first/answer_shape.rs"]
mod answer_shape;
#[path = "agent_first/voice_events.rs"]
mod voice_events;
#[path = "voice_retry.rs"]
mod voice_retry;
pub(in crate::bridge_codex) use voice_retry::{renewal, setup_observer};

/// The media peer's negotiation deadline (`echo_media::PeerConfig`, 15 s)
/// counts from its offer and must still cover the voice start, its answer and
/// ICE/DTLS (1.3 s measured, baselines). A held offer older than this is
/// renewed when the agent turn ends: a turn past the deadline left the voice
/// an expired peer, whose answer could not be applied.
const OFFER_FRESH: Duration = Duration::from_secs(5);
/// The answer's share of the pinned item bound (four bytes a token).
const ANSWER_MAX_BYTES: usize = 16_384;
const ANSWERED: &str = "The agent has already done the user's typed request above. Speak its answer to the \
     user now as your reply, briefly; do not delegate the request again. The agent's answer: ";
/// A retry's answer item: only the answer, as plain sentences, to speak. The
/// retry has no user request item to act on (`voice_retry::answer_only`).
const SPOKEN: &str = "The user's request is already done. Speak this answer to the user now as your reply, in a \
     few plain spoken sentences; do not search, delegate or call a function. The answer: ";
/// The agent turn's own developer context (`turn/start.additionalContext`):
/// its answer is spoken, not read. Measured on the Echo (dev.69, 2026-12-12):
/// after a tool-heavy turn, a ~3.8k character answer of tables and links left
/// the voice silent, twice, and its plain retry too, while plain prose after
/// the same searches spoke. The voice gets only its prompt and these items,
/// never the thread's history, so the answer itself must be speakable. The
/// set stays on the thread: later answers on the call are spoken as well.
const SPOKEN_FORMAT: &str = "Your final answer to this request will be spoken aloud by a voice, not read. \
     Write it as plain spoken prose: a few short sentences, at most about 600 characters, with every fact \
     the user needs. No tables, lists, headings, code, markdown or URLs. If you can show things on the \
     screen, put the details there, such as a table, a list or links, and say in one sentence that they \
     are on the screen.";
const DONE: &str = "The agent has already done the user's typed request above. Tell the user in one short \
     sentence that it is done; do not delegate the request again.";
const FAILED: &str = "The agent could not finish the user's typed request above. Tell the user so in one \
     short sentence; do not delegate the request again.";

#[derive(Default)]
pub(in crate::bridge_codex) struct AgentFirst {
    stage: Stage,
    /// The held realtime start, completed with the answer when the turn ends.
    params: Option<Value>,
    /// The turn/start, then the realtime start, whose reply `next` reads.
    pending: Option<RequestId>,
    turn: Option<String>,
    answer: Option<String>,
    sdp: Option<String>,
    /// When the offer in the voice start was made: the peer's own
    /// negotiation deadline counts from it (`echo_media::PeerConfig`).
    offered: Option<Instant>,
    /// The voice start as sent, for a retry (`voice_retry`).
    last: Option<Value>,
    /// The answer as plain sentences, which a retry speaks instead, and the
    /// same once no voice spoke it, for the screen (`take_unspoken`).
    plain: Option<String>,
    unspoken: Option<String>,
    /// When a connected voice that has not spoken is retried or given up.
    due: Option<Instant>,
    heard: bool,
    retried: bool,
    /// When the agent's answer was handed to the voice, and the last voice
    /// attempt whose first sound is traced (`call.voice_first_audio`).
    answered: Option<Instant>,
    audio_noted: u8,
    /// The last voice attempt whose uplink is traced (`call.voice_uplink`).
    uplink_noted: u8,
    /// The retry's stop closed the silent voice; the fresh peer's offer.
    closed: bool,
    offer: Option<String>,
    /// A Live voice's wake: its quiet gate and its one re-request.
    pub(in crate::bridge_codex) live_wake: super::LiveWake,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Stage {
    #[default]
    Off,
    Held,
    Running,
    Starting,
    Live,
    /// The silent voice is stopping while a fresh peer makes its offer.
    Renewing,
    /// The agent turn ended with a stale offer: a fresh peer makes its offer.
    Offering,
}

impl AgentFirst {
    /// No text start's agent turn is running or starting its voice: a
    /// delegated answer is the open voice's to speak (`live_wake`).
    pub(super) fn voice_owns_answers(&self) -> bool {
        matches!(self.stage, Stage::Off | Stage::Live)
    }

    pub(in crate::bridge_codex) fn pending(&self) -> Option<RequestId> {
        self.pending.clone()
    }

    /// No voice is started: there is no realtime session to stop.
    pub(in crate::bridge_codex) fn before_live(&self) -> bool {
        matches!(
            self.stage,
            Stage::Held | Stage::Running | Stage::Renewing | Stage::Offering
        )
    }

    /// The media is not live yet, whatever the call's phase says.
    pub(in crate::bridge_codex) fn holds_media(&self) -> bool {
        self.stage != Stage::Off
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Call<'_, R, W> {
    /// Hold a v3 text start's realtime start instead of sending it. True
    /// when held: the call is active for the agent turn, without media.
    pub(in crate::bridge_codex) fn hold_live(
        &mut self,
        options: &Options<'_>,
        offer: &str,
        offered: Instant,
    ) -> Result<bool, Error> {
        if options.protocol() != echo_config::LiveProtocol::Live || self.first_text.is_none() || self.quiet_first_text {
            return Ok(false);
        }
        if self.phase != Phase::Starting || self.thread.is_none() || offer.trim().is_empty() {
            self.fail();
            return Err(Error::Input);
        }
        let (params, _) = self.realtime_params(options, offer)?;
        self.agent_first = AgentFirst {
            stage: Stage::Held,
            params: Some(params),
            offered: Some(offered),
            ..AgentFirst::default()
        };
        self.phase = Phase::Active;
        self.note("call.realtime_start_held", json!({}))?;
        Ok(true)
    }

    /// Start the held call's text as the agent's turn. False when not held.
    pub(in crate::bridge_codex) fn start_agent_turn(&mut self, text: &str) -> Result<bool, Error> {
        if self.agent_first.stage != Stage::Held {
            return Ok(false);
        }
        let params = json!({
            "threadId": self.thread,
            "input": [{"type": "text", "text": text}],
            "additionalContext": {"spoken_answer": {"value": SPOKEN_FORMAT, "kind": "application"}},
        });
        let id = self.io.begin_request("turn/start", &params).map_err(rpc_error)?;
        self.agent_first.pending = Some(id);
        self.agent_first.stage = Stage::Running;
        self.note(
            "call.text_sent",
            json!({"chars": text.chars().count(), "via": "agent_turn"}),
        )?;
        Ok(true)
    }

    pub(in crate::bridge_codex) fn agent_turn_started(&mut self, turn: &str) {
        if self.agent_first.stage == Stage::Running && self.agent_first.turn.is_none() {
            self.agent_first.turn = Some(turn.to_owned());
        }
    }

    /// The agent turn's final text, kept only until the voice starts.
    pub(in crate::bridge_codex) fn agent_answer(&mut self, turn: &str, text: &str) {
        if self.agent_first.stage == Stage::Running && self.agent_first.turn.as_deref() == Some(turn) {
            self.agent_first.answer = Some(text.to_owned());
        }
    }

    /// The agent turn ended: start the voice with the text and the answer.
    /// The time the voice is owed to speak the answer, when this was the
    /// agent-first turn and its answer went to the voice.
    pub(in crate::bridge_codex) fn agent_turn_completed(
        &mut self,
        turn: &str,
        status: &str,
    ) -> Result<Option<Duration>, Error> {
        let first = &mut self.agent_first;
        if first.stage != Stage::Running || first.turn.as_deref().is_some_and(|own| own != turn) {
            return Ok(None);
        }
        let mut params = first.params.take().ok_or(Error::Input)?;
        let answer = first.answer.take();
        let mut fields = json!({"chars": 0});
        let item = match (status, answer) {
            ("completed", Some(answer)) => {
                let bound = bounded(&answer);
                fields = answer_shape::shape(bound, bound.len() < answer.len());
                fields["chars"] = bound.chars().count().into();
                self.agent_first.plain = Some(answer_shape::plain(bound));
                format!("{ANSWERED}{bound}")
            }
            ("completed", None) => DONE.to_owned(),
            _ => FAILED.to_owned(),
        };
        let items = params["initialItems"].as_array_mut().ok_or(Error::Input)?;
        items.push(json!({"role": "developer", "text": item}));
        (fields["items"], fields["status"]) = (items.len().into(), status.into());
        (self.agent_first.last, self.agent_first.answered) = (Some(params), Some(Instant::now()));
        self.note("call.agent_answered", fields)?;
        let age = self.agent_first.offered.map(|at| at.elapsed());
        if age.is_some_and(|age| age >= OFFER_FRESH) {
            self.agent_first.stage = Stage::Offering;
            self.note("call.offer_renewing", json!({"offer_age_ms": age.map(millis)}))?;
        } else {
            self.start_answer(None, "agent_turn")?;
        }
        Ok(Some(voice_retry::VOICE_OWED))
    }

    /// Start the voice with the agent's answer, which it speaks as its reply.
    fn start_answer(&mut self, offer: Option<String>, after: &str) -> Result<(), Error> {
        self.start_voice(offer, after)?;
        self.note("call.response_requested", json!({"via": "agent_answer"}))
    }

    /// Send the voice start as last sent, with a fresh peer's offer if given.
    fn start_voice(&mut self, offer: Option<String>, after: &str) -> Result<(), Error> {
        let mut params = self.agent_first.last.clone().ok_or(Error::Input)?;
        if let Some(offer) = offer {
            params["transport"]["sdp"] = offer.into();
            self.agent_first.offered = Some(Instant::now());
        }
        let id = self
            .io
            .begin_request("thread/realtime/start", &params)
            .map_err(rpc_error)?;
        if let Some(old) = self.agent_first.pending.replace(id) {
            self.io.cancel(&old);
        }
        self.agent_first.stage = Stage::Starting;
        let shape = answer_shape::start_shape(&params);
        self.agent_first.last = Some(params);
        self.note(
            "call.realtime_start_sent",
            json!({"voice_source": "account", "after": after, "shape": shape}),
        )
    }

    /// The started voice's answer SDP, for the media owner to apply.
    pub(in crate::bridge_codex) fn agent_sdp(&mut self, params: &Value) -> Result<(), Error> {
        if self.agent_first.stage != Stage::Starting || params["threadId"].as_str() != self.thread.as_deref() {
            return Ok(());
        }
        let sdp = params["sdp"]
            .as_str()
            .filter(|sdp| !sdp.trim().is_empty())
            .ok_or(Error::Decode)?;
        self.agent_first.sdp = Some(sdp.to_owned());
        self.agent_first.stage = Stage::Live;
        self.note("call.answer_received", json!({}))
    }

    /// Settle a read reply: a refused turn or voice start ends the call. A
    /// refused retry leaves the run to its response wait (`no_response`).
    pub(in crate::bridge_codex) fn agent_reply(&mut self, reply: Result<Value, RpcError>) -> Result<(), RpcError> {
        if let Some(id) = self.agent_first.pending.take() {
            self.io.cancel(&id);
        }
        if self.agent_first.retried && matches!(reply, Err(RpcError::Remote(_))) {
            self.agent_first.heard = true;
            return Ok(());
        }
        reply.map(|_| ())
    }

    /// Stop a call whose voice never started: interrupt a running agent turn.
    pub(in crate::bridge_codex) async fn stop_before_live(&mut self) -> Result<(), Error> {
        if let Some(id) = self.agent_first.pending.take() {
            self.io.cancel(&id);
        }
        if let (Stage::Running, Some(turn)) = (self.agent_first.stage, self.agent_first.turn.clone()) {
            let params = json!({"threadId": self.thread, "turnId": turn});
            let id = self.io.begin_request("turn/interrupt", &params).map_err(rpc_error)?;
            // A turn that already ended refuses the interrupt; the call still stops.
            let _ = self.io.wait_reply(&id).await;
        }
        self.agent_first = AgentFirst::default();
        Ok(())
    }

    pub(in crate::bridge_codex) fn take_agent_sdp(&mut self) -> Option<String> {
        self.agent_first.sdp.take()
    }

    fn note(&mut self, event: &str, fields: Value) -> Result<(), Error> {
        self.setup_trace
            .as_mut()
            .map_or(Ok(()), |trace| trace.record(event, None, fields))
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: echo_media::MediaPeer> super::super::MediaCall<'_, R, W, P> {
    /// Apply the started voice's answer once `next` has read it.
    pub(in crate::bridge_codex) async fn agent_live(&mut self) -> Result<(), Error> {
        let Some(sdp) = self.call.take_agent_sdp() else {
            return Ok(());
        };
        if let Err(error) = self.peer.apply_answer(&sdp).await {
            // A fixed cause and the offer's age; never the answer or its SDP.
            let age = self.call.agent_first.offered.map(|at| millis(at.elapsed()));
            let fields = json!({"cause": error.name(), "offer_age_ms": age});
            self.call.note("call.answer_failed", fields)?;
            return Err(Error::Unavailable);
        }
        self.call.note("call.answer_applied", json!({}))
    }

    /// Before the held voice's media connects, and while a silent one is
    /// renewed, microphone frames are dropped and nothing is received.
    pub(in crate::bridge_codex) fn media_held(&self) -> bool {
        let first = &self.call.agent_first;
        first.holds_media()
            && (first.stage == Stage::Renewing || *self.peer.states().borrow() != echo_media::PeerState::Connected)
    }
}

fn millis(age: Duration) -> u64 {
    u64::try_from(age.as_millis()).unwrap_or(u64::MAX)
}

pub(super) fn bounded(answer: &str) -> &str {
    bounded_to(answer, ANSWER_MAX_BYTES)
}

fn bounded_to(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(test)]
#[path = "agent_first_tests.rs"]
mod tests;
