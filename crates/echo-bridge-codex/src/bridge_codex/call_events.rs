use super::{Call, Event, Options, Phase, call_live};
use crate::Error;
use echo_bridge_world::bridge_presentation::QUOTA;
use echo_codex::{
    codex_protocol::{KnownNotification, Message, RealtimeStart, live_api_start},
    codex_rpc::RpcError,
};
use echo_config::{LiveProtocol, RealtimeTurn, RealtimeVad};
use serde_json::json;
use tokio::io::{AsyncRead, AsyncWrite};

pub(super) mod images;

/// A v2 call's `audio.input` turn detection and noise reduction. The server's
/// speech start alone cuts a reply, so it must hear the user over the Echo's
/// own voice; its end creates the reply, after Codex's 500 ms of silence.
pub(super) fn audio_input(turn: RealtimeTurn) -> serde_json::Value {
    let detection = match turn.vad {
        RealtimeVad::Server { threshold } => json!({
            "type": "server_vad", "threshold": f64::from(threshold) / 100.0, "silence_duration_ms": 500,
            "create_response": true, "interrupt_response": true
        }),
        RealtimeVad::Semantic { eagerness } => json!({
            "type": "semantic_vad", "eagerness": eagerness.as_str(),
            "create_response": true, "interrupt_response": true
        }),
    };
    let noise = turn.noise_reduction.as_str().map(|kind| json!({ "type": kind }));
    json!({ "turn_detection": detection, "noise_reduction": noise })
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Call<'_, R, W> {
    /// `live` starts GPT-Live (v3) in the account's voice; `realtime` starts
    /// the Realtime API (v2) with the configured model, voice and reasoning
    /// effort, which takes no initial items, so its instructions carry the
    /// prompt alone. `live_api` starts the public Live API with its own model,
    /// voice and eagerness.
    pub(super) async fn negotiate(&mut self, options: &Options<'_>, offer: &str) -> Result<String, Error> {
        let (params, fields) = self.realtime_params(options, offer)?;
        let request = self
            .io
            .begin_request("thread/realtime/start", &params)
            .map_err(super::rpc_error)?;
        self.io.flush().await.map_err(super::rpc_error)?;
        if let Some(trace) = &mut self.setup_trace {
            trace.record("call.realtime_start_sent", None, fields)?;
        }
        self.io.wait_reply(&request).await.map_err(super::rpc_error)?;
        let answer = self.answer().await?;
        if let Some(trace) = &mut self.setup_trace {
            trace.record("call.answer_received", None, json!({}))?;
        }
        Ok(answer)
    }

    /// The realtime start and its trace fields; a v3 or Live API text start's
    /// text closes the Live history (`live_history`).
    pub(super) fn realtime_params(
        &mut self,
        options: &Options<'_>,
        offer: &str,
    ) -> Result<(serde_json::Value, serde_json::Value), Error> {
        self.protocol = options.protocol();
        let thread = self.thread.as_deref().ok_or(Error::Input)?;
        let live = options.connections.map(|config| &config.live);
        // A call without a config runs GPT-Live (`Options::protocol`).
        let (start, fields) = match (self.protocol, live) {
            (LiveProtocol::Realtime, Some(live)) => (
                serde_json::to_value(
                    RealtimeStart::realtime(
                        thread,
                        offer,
                        &live.realtime_model,
                        &live.realtime_voice,
                        &live.realtime_effort,
                    )
                    .with_client_tools(self.client.specs())
                    .with_handoff_image(self.client.handoff_image())
                    .with_audio_input(audio_input(live.realtime_turn)),
                ),
                json!({"voice_source":"config","protocol":"realtime", "turn": audio_input(live.realtime_turn)}),
            ),
            (LiveProtocol::LiveApi, Some(live)) => (
                Ok(live_api_start(
                    thread,
                    offer,
                    &live.live_model,
                    &live.live_voice,
                    live.speech_eagerness.as_str(),
                    self.client.handoff_image(),
                )),
                json!({"voice_source":"config","protocol":"live_api"}),
            ),
            (LiveProtocol::Live, _) | (_, None) => (
                serde_json::to_value(RealtimeStart::new(thread, offer)),
                json!({"voice_source":"account"}),
            ),
        };
        let mut params = start.map_err(|_| Error::Decode)?;
        params["prompt"] = options.prompt.into();
        let first_text = self.first_text.as_deref();
        let items = match self.protocol {
            LiveProtocol::Live => live_history(options.prompt, first_text),
            // The public route honours the session's instructions.
            LiveProtocol::LiveApi => live_history("", first_text),
            LiveProtocol::Realtime => None,
        };
        if let Some(items) = items {
            params["initialItems"] = items;
        }
        Ok((params, fields))
    }

    async fn answer(&mut self) -> Result<String, Error> {
        loop {
            let message = self.io.next_event().await.map_err(super::rpc_error)?;
            if let Message::Notification { method, params, .. } = &message
                && method == "thread/realtime/sdp"
                && params["threadId"].as_str() == self.thread.as_deref()
            {
                return params["sdp"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .ok_or(Error::Decode);
            }
            self.defer_event(message)?;
        }
    }

    pub(super) fn defer_event(&mut self, message: Message) -> Result<(), Error> {
        match self.project(message)? {
            Event::Closed => Err(Error::Unavailable),
            Event::Other => Ok(()),
            _ if self.early.len() == 32 => Err(Error::Unavailable),
            event => {
                self.early.push_back(event);
                Ok(())
            }
        }
    }

    pub(super) fn project(&mut self, message: Message) -> Result<Event, Error> {
        match message {
            Message::Request { id, method, params } => {
                // Unknown or foreign requests are answered without an effect.
                if method == "item/tool/call" && params["threadId"].as_str() == self.thread.as_deref() {
                    let call = serde_json::from_value(params).map_err(|_| Error::Decode)?;
                    if let Some(trace) = &mut self.tool_trace {
                        trace.request(&id, &call)?;
                    }
                    return Ok(Event::Tool { id, call });
                }
                self.io
                    .respond(&id, &serde_json::json!({"contentItems":[],"success":false}))
                    .map_err(super::rpc_error)?;
                Ok(Event::Other)
            }
            Message::Notification { method, params, raw } => {
                // A login has no thread; only the one the owner waits for is routed.
                if method == "mcpServer/oauthLogin/completed" {
                    return Ok(self.login_completed(&params));
                }
                if self.thread.is_none() || params["threadId"].as_str() != self.thread.as_deref() {
                    return Ok(Event::Other);
                }
                self.trace_notification(&method, &params)?;
                if method == "thread/realtime/itemAdded" {
                    return Ok(self.realtime_item(&params["item"]));
                }
                if method == "item/completed" {
                    self.agent_item(&params);
                    self.generated_image(&params);
                    return Ok(Event::Other);
                }
                if method == "thread/realtime/sdp" {
                    self.agent_sdp(&params)?;
                    return Ok(Event::Other);
                }
                if matches!(method.as_str(), "turn/started" | "turn/completed") {
                    return self.turn_lifecycle(&method, &params);
                }
                self.notification(&method, raw)
            }
            _ => Ok(Event::Other),
        }
    }

    fn turn_lifecycle(&mut self, method: &str, params: &serde_json::Value) -> Result<Event, Error> {
        let turn = params["turn"]["id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control))
            .ok_or(Error::Decode)?
            .to_owned();
        let thread = self.thread.clone().ok_or(Error::Decode)?;
        if method == "turn/completed"
            && self
                .interrupted
                .as_ref()
                .is_some_and(|interrupted| interrupted.thread_id == thread && interrupted.turn_id == turn)
        {
            if params["turn"]["status"] == "interrupted"
                && let Some(trace) = &mut self.tool_trace
                && let Some(interrupted) = &self.interrupted
            {
                trace.interrupt("turn.interrupted", interrupted)?;
            }
            self.interrupted = None;
        }
        Ok(if method == "turn/started" {
            if let Some(images) = &mut self.images {
                images.turn = Some(turn.clone());
            }
            self.agent_turn_started(&turn);
            // A wake's voice that delegates has answered it; the answer is
            // owed when the turn completes (`handback_owed`).
            self.agent_first.live_wake.delegated(&turn);
            Event::TurnStarted { thread, turn }
        } else {
            if let Some(images) = &mut self.images
                && images.turn.as_deref() == Some(&turn)
            {
                images.turn = None;
            }
            let voice_owed = self.agent_turn_completed(&turn, params["turn"]["status"].as_str().unwrap_or(""))?;
            let owed = self.agent_first.live_wake.owed(&turn);
            let answer = self.answered.take_if(|(answered, _)| *answered == turn);
            if let Some((_, text)) = answer.as_ref().filter(|_| owed) {
                self.handback_owed(text);
            }
            Event::TurnCompleted {
                thread,
                turn,
                answered: answer.is_some(),
                voice_owed,
            }
        })
    }

    /// Final runner text is handed back to the voice; commentary is not.
    fn agent_item(&mut self, params: &serde_json::Value) {
        let item = &params["item"];
        if item["type"] == "agentMessage"
            && item["phase"].as_str().is_none_or(|phase| phase == "final_answer")
            && item["text"].as_str().is_some_and(|text| !text.trim().is_empty())
            && let Some(turn) = params["turnId"].as_str()
        {
            let text = item["text"].as_str().unwrap_or_default();
            self.agent_answer(turn, text);
            self.answered = Some((turn.into(), text.into()));
        }
    }

    fn realtime_item(&mut self, item: &serde_json::Value) -> Event {
        match item["type"].as_str() {
            Some("input_audio_buffer.speech_started") => Event::SpeechStarted,
            Some("input_audio_buffer.speech_stopped") => Event::SpeechStopped,
            Some("handoff_request") => {
                let id = item["handoff_id"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control));
                if let Some(id) = id
                    && self.handoffs.len() < 1024
                    && self.handoffs.insert(id.into())
                    && let Ok(id) = echo_contracts::ids::DelegationId::new(id)
                {
                    return Event::ReplyHandoff(id);
                }
                Event::Other
            }
            _ => Event::Other,
        }
    }

    pub(super) async fn flush_tool_answer(&mut self) -> Result<(), Error> {
        self.io.flush().await.map_err(super::rpc_error)
    }

    fn trace_notification(&mut self, method: &str, params: &serde_json::Value) -> Result<(), Error> {
        if let Some(trace) = &mut self.tool_trace {
            // Requested stop is Phase::Starting; only an unsolicited active
            // closure is a failure. Projection and shutdown behavior stay intact.
            if method == "thread/realtime/closed" && self.phase == Phase::Active {
                trace.close("failed", Some("realtime_closed"))?;
            }
            trace.notification(method, params)?;
        }
        Ok(())
    }

    fn notification(&mut self, method: &str, raw: serde_json::Value) -> Result<Event, Error> {
        if !matches!(
            method,
            "thread/realtime/transcript/delta"
                | "thread/realtime/transcript/done"
                | "thread/realtime/error"
                | "thread/realtime/closed"
        ) {
            return Ok(Event::Other);
        }
        match serde_json::from_value::<KnownNotification>(raw).map_err(|_| Error::Decode)? {
            KnownNotification::TranscriptDelta(delta) => Ok(Event::Transcript {
                role: delta.role,
                text: delta.delta,
                done: false,
            }),
            KnownNotification::TranscriptDone(done) if done.role == "assistant" => {
                Ok(Event::ReplyDone { text: done.text })
            }
            KnownNotification::TranscriptDone(done) => Ok(Event::Transcript {
                role: done.role,
                text: done.text,
                done: true,
            }),
            KnownNotification::Closed(_) => {
                self.phase = Phase::Closed;
                Ok(Event::Closed)
            }
            KnownNotification::Error(error) => {
                self.realtime_error = true;
                let live_api = self.protocol == LiveProtocol::LiveApi;
                Err(if live_api && call_live::quota_refusal(&error.message) {
                    QUOTA
                } else {
                    Error::Unavailable
                })
            }
            _ => Ok(Event::Other),
        }
    }
}

#[must_use]
pub fn rpc_error(error: RpcError) -> Error {
    match error {
        RpcError::Deadline => Error::Deadline,
        RpcError::Malformed => Error::Decode,
        _ => Error::Unavailable,
    }
}

/// The chatgpt call route was measured to drop session `instructions` on v3
/// calls, so the prompt also opens the Live history as a developer item. The
/// pin refuses an item past 8192 estimated tokens (four bytes each); a longer
/// prompt is sent as `prompt` only. A Port OS text start's text closes the
/// history as the user's turn: the call is created with it, and the Live voice
/// begins inference as the peer connects.
pub(super) fn live_history(prompt: &str, first_text: Option<&str>) -> Option<serde_json::Value> {
    let developer =
        (!prompt.is_empty() && prompt.len() <= 32_768).then(|| json!({"role": "developer", "text": prompt}));
    let items: Vec<_> = developer
        .into_iter()
        .chain(first_text.map(|text| json!({"role": "user", "text": text})))
        .collect();
    (!items.is_empty()).then(|| json!(items))
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: echo_media::MediaPeer> super::MediaCall<'_, R, W, P> {
    /// The protocol this call was started on: vision runs only under `Realtime`.
    #[must_use]
    pub fn protocol(&self) -> LiveProtocol {
        self.call.protocol()
    }

    /// The call's `oai-events` sender for camera frames and typed text: only a
    /// Realtime API (v2) call takes conversation items on it.
    pub(crate) fn events(&self) -> Option<std::sync::Arc<dyn echo_media::EventChannel>> {
        match self.protocol() {
            LiveProtocol::Realtime => self.peer.events(),
            LiveProtocol::Live | LiveProtocol::LiveApi => None,
        }
    }
}
