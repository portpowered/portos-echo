//! A Realtime API (v2) call's own `oai-events` server events. Codex's v2
//! sideband relays neither the end of the WebRTC output audio nor the end of
//! the user's speech, so the call reads both from its data channel:
//! - the reply's end (`ReplyDone`, from the transcript) waits until the server
//!   has sent the reply's audio (`output_audio_buffer.stopped` or `.cleared`)
//!   and a short tail has arrived, so every audible frame still plays;
//! - `input_audio_buffer.speech_started` and `.speech_stopped` become
//!   `SpeechStarted` and `SpeechStopped`. The channel is the call's own report
//!   of the user's speech, so the sideband's relayed speech start is dropped:
//!   one start per user turn, and the earliest.
//! - the same speech events, the commit and the reply to it pace the camera
//!   view: it sends no frame from the end of the user's speech until the
//!   first response for it is created, so no picture becomes the newest item
//!   that reply reads; frames flow again while it plays.
//! - a finished call to one of the voice's own tools runs here (`client`).
//!
//! A held end keeps the events behind it in order; a user's speech, a new
//! reply (its first transcript delta) or the call's end releases it at once.
//! The wait belongs to the response whose audio the server last started: a
//! late report for a response it replaced, such as the reply a barge
//! cancelled, ends nothing, and another reply end that comes while one is
//! held waits with it. A v3 call has no reader here, and a Live API call's
//! events are read by `call_live`, which this one feeds.
use super::{Event, call_live::Live};
use crate::bridge_vision::uplink::CallMedia;
use echo_bridge_world::bridge_pacing::QUIET;
use echo_config::LiveProtocol;
use echo_media::{EventChannel, EventRecv, PcmFrame};
use std::{collections::VecDeque, sync::Arc, task::Poll, time::Duration};
use tokio::time::Instant;

/// RTP still in flight when the server reports the reply's audio sent.
pub(super) const AUDIO_TAIL: Duration = Duration::from_millis(200);
/// How long a reply's end waits for its audio to be reported started.
pub(super) const START_WAIT: Duration = Duration::from_millis(500);
/// The longest a reply's end waits for its audio to end; the server reports
/// the end of every reply's audio, so this only bounds a lost report.
pub(super) const MAX_HOLD: Duration = Duration::from_secs(10);
/// While the server still sends the reply, a held end also waits this long
/// past its last audible frame: a reply longer than `MAX_HOLD` plays whole.
pub(super) const AUDIO_GAP: Duration = Duration::from_secs(2);
/// Events kept behind a held reply's end before it is released anyway.
const BEHIND: usize = 32;

#[derive(Default)]
pub(super) struct Realtime {
    events: Option<Arc<dyn EventChannel>>,
    /// The server is sending reply audio: started, not yet stopped or cleared.
    playing: bool,
    /// The response whose audio the server last started, when it said.
    current: Option<String>,
    /// When the server last finished sending reply audio.
    stopped_at: Option<Instant>,
    held: Option<Held>,
    /// The Live API's reader, on a `live_api` call: every event is its own.
    pub(super) live: Option<Live>,
    /// The peer's parts a Live API call's camera view sends on.
    camera: tokio::sync::watch::Sender<CallMedia>,
    phase: phase::Phase,
    /// The uplink's evenness for the agent-first voice attempt (`take_pacing`).
    pacing: std::sync::Mutex<pacing::Pacing>,
    answer: Answer,
    /// The voice's own tools (`client`), their calls still running, and each
    /// call's response with word of its output sent.
    tools: Vec<client::ClientTool>,
    run_token: Option<Arc<()>>,
    running: tokio::task::JoinSet<()>,
    sent: Vec<(String, tokio::sync::oneshot::Receiver<()>)>,
}

/// The reply to the user's speech, as far as the server reported it.
#[derive(Default)]
enum Answer {
    #[default]
    None,
    /// The speech ended or was committed; no response for it yet.
    Due,
    /// The response that answers it.
    Replying(String),
}

struct Held {
    reply: Event,
    until: Instant,
    behind: VecDeque<Event>,
}

impl Realtime {
    /// The reader a call on `protocol` needs of its peer's `events`. GPT-Live
    /// (v3) has none: Codex's sideband tells it everything.
    pub(super) fn for_call(protocol: LiveProtocol, events: Option<Arc<dyn EventChannel>>) -> Self {
        match protocol {
            LiveProtocol::Live => Self::default(),
            LiveProtocol::Realtime => Self::new(events),
            LiveProtocol::LiveApi => Self {
                live: Some(Live::default()),
                ..Self::new(events)
            },
        }
    }

    /// A Live API call's peer was replaced before it connected: read the new one's events.
    pub(super) fn rewire(&mut self, media: CallMedia) {
        if self.live.is_some() {
            self.events.clone_from(&media.events);
            self.camera.send_replace(media);
        }
    }

    /// What the camera view of a Live API call sends on, also after its peer is replaced.
    pub(super) fn camera(&self) -> tokio::sync::watch::Receiver<CallMedia> {
        self.camera.subscribe()
    }

    /// The downlink held sound: a Live API reply is still being spoken.
    pub(super) fn sounded(&mut self, now: Instant) {
        if let Some(live) = &mut self.live {
            live.sounded(now);
        }
    }

    /// The reply was cut: a Live API reply's next words are another reply's.
    pub(super) fn cut(&mut self) {
        if let Some(live) = &mut self.live {
            live.cut();
        }
    }

    pub(super) fn new(events: Option<Arc<dyn EventChannel>>) -> Self {
        Self {
            events,
            ..Self::default()
        }
    }

    /// The next server event; pending forever without a channel.
    pub(super) fn receive(&self) -> EventRecv {
        match &self.events {
            Some(events) => events.recv_event(),
            None => Box::pin(std::future::pending()),
        }
    }

    /// When a held reply's end is due.
    pub(super) fn due(&self) -> Option<Instant> {
        if let Some(live) = &self.live {
            return live.due();
        }
        self.held.as_ref().map(|held| held.until)
    }

    /// The held end and the events behind it, once due.
    pub(super) fn release_due(&mut self, now: Instant) -> VecDeque<Event> {
        if let Some(live) = &mut self.live {
            return live.release_due(now);
        }
        match &self.held {
            Some(held) if held.until <= now => self.release(),
            _ => VecDeque::new(),
        }
    }

    /// One server event: the playback state changes, or a call event.
    pub(super) fn server_event(&mut self, event: Option<String>, now: Instant) -> VecDeque<Event> {
        let Some(event) = event else {
            // The peer ended; its media and the call report that themselves.
            self.events = None;
            if let Some(live) = &mut self.live {
                live.channel_ended();
            }
            return self.release();
        };
        let event = serde_json::from_str::<serde_json::Value>(&event).unwrap_or_default();
        self.phase.event(event["type"].as_str().unwrap_or("invalid"));
        if let Some(live) = &mut self.live {
            return live.server_event(&event, now);
        }
        self.answer(&event);
        let response = event["response_id"].as_str();
        match event["type"].as_str() {
            Some("output_audio_buffer.started") => {
                self.playing = true;
                self.current = response.map(str::to_owned);
                if let Some(held) = &mut self.held {
                    held.until = held.until.max(now + MAX_HOLD);
                }
            }
            Some("output_audio_buffer.stopped" | "output_audio_buffer.cleared") => self.stopped(response, now),
            Some("input_audio_buffer.speech_started") => return self.order(Event::SpeechStarted, now),
            Some("input_audio_buffer.speech_stopped") => return self.order(Event::SpeechStopped, now),
            Some("response.output_item.done") => self.client_call(&event),
            Some("response.done") => self.client_done(&event["response"]),
            _ => {}
        }
        VecDeque::new()
    }

    /// Pace the camera view by the user's speech: from its end until the
    /// first response created for it, the view holds its frames; that
    /// response's input is then fixed. A response that calls a tool is not
    /// the answer yet: the reply that follows its output is, which can say
    /// the rest. A call to `remain_silent`, or a cancelled one to the voice's
    /// own tool, has no reply after it (`client::follows`). Frames flow
    /// during both, since each reply's newest input is the tool's output.
    fn answer(&mut self, event: &serde_json::Value) {
        let response = event["response"]["id"].as_str();
        match (event["type"].as_str(), &self.answer) {
            (Some("input_audio_buffer.speech_started"), _) => {
                self.answer = Answer::None;
                crate::bridge_vision::speech(true);
            }
            (Some("input_audio_buffer.speech_stopped" | "input_audio_buffer.committed"), Answer::None) => {
                self.answer = Answer::Due;
                crate::bridge_vision::speech(false);
            }
            (Some("response.created"), Answer::Due) => {
                if let Some(response) = response {
                    self.answer = Answer::Replying(response.to_owned());
                    crate::bridge_vision::reply_started();
                }
            }
            (Some("response.done"), Answer::Replying(replying)) if response == Some(replying.as_str()) => {
                self.answer = if self.follows(&event["response"]) {
                    Answer::Due
                } else {
                    Answer::None
                };
            }
            _ => {}
        }
    }

    /// The server sent the last of a response's audio. A report for another
    /// response than the one it last started is late: that response was
    /// replaced, so the playing one goes on and its held end keeps waiting.
    fn stopped(&mut self, response: Option<&str>, now: Instant) {
        if let (Some(response), Some(current)) = (response, &self.current)
            && response != current
        {
            return;
        }
        self.playing = false;
        self.stopped_at = Some(now);
        if let Some(held) = &mut self.held {
            held.until = held.until.min(now + AUDIO_TAIL);
        }
    }

    /// One reply frame arrived: audible audio the server still sends keeps a
    /// held end waiting, however long the reply.
    pub(super) fn audio(&mut self, frame: &PcmFrame, now: Instant) {
        if let Some(held) = &mut self.held
            && self.playing
            && frame.iter().any(|sample| sample.unsigned_abs() > QUIET)
        {
            held.until = held.until.max(now + AUDIO_GAP);
        }
    }

    /// One call event, in order: what to deliver now, oldest first. The
    /// sideband's speech start is the channel's, relayed later: dropped.
    pub(super) fn control(&mut self, event: Event, now: Instant) -> VecDeque<Event> {
        if let Some(live) = &mut self.live {
            return live.control(event, now);
        }
        if matches!(event, Event::SpeechStarted) && self.events.is_some() {
            return VecDeque::new();
        }
        self.order(event, now)
    }

    fn order(&mut self, event: Event, now: Instant) -> VecDeque<Event> {
        if let Some(held) = &mut self.held {
            // A second end with no reply between them waits for the same audio.
            let releases = matches!(event, Event::SpeechStarted | Event::Closed)
                || matches!(&event, Event::Transcript { role, done: false, .. } if role == "assistant")
                || held.behind.len() == BEHIND;
            if !releases {
                held.behind.push_back(event);
                return VecDeque::new();
            }
            let mut out = self.release();
            out.push_back(event);
            return out;
        }
        if !matches!(event, Event::ReplyDone { .. }) || self.events.is_none() {
            return VecDeque::from([event]);
        }
        // Events that arrived before the end go first, and set the playback state.
        let mut out = self.read_ready(now);
        let until = if self.playing {
            now + MAX_HOLD
        } else {
            match self.stopped_at {
                // The audio already ended: only its tail may still be in flight.
                Some(at) if now.saturating_duration_since(at) < START_WAIT => at + AUDIO_TAIL,
                // No audio reported yet: the channel may trail the transcript.
                _ => now + START_WAIT,
            }
        };
        if until <= now {
            out.push_back(event);
        } else {
            self.held = Some(Held {
                reply: event,
                until,
                behind: VecDeque::new(),
            });
        }
        out
    }

    /// Apply the server events already received, without waiting for more;
    /// the call events among them, in order. Nothing is held while this runs.
    fn read_ready(&mut self, now: Instant) -> VecDeque<Event> {
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        let mut out = VecDeque::new();
        while self.events.is_some() {
            match self.receive().as_mut().poll(&mut context) {
                Poll::Ready(event) => out.extend(self.server_event(event, now)),
                Poll::Pending => break,
            }
        }
        out
    }

    fn release(&mut self) -> VecDeque<Event> {
        let Some(mut held) = self.held.take() else {
            return VecDeque::new();
        };
        held.behind.push_front(held.reply);
        held.behind
    }
}

mod client;
mod pacing;
mod phase;
pub(super) use client::Client;
pub use client::ClientTool;
#[cfg(test)]
mod tests;
