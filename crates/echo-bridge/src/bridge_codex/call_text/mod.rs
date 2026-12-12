//! Bounded appendText operations on the existing call and event owner.
mod agent_first;
mod live_wake;
mod owned;
mod wake;
pub(super) use agent_first::{AgentFirst, renewal, setup_observer};
use live_wake::LiveWake;
pub(super) use owned::Owned;

use super::{Call, Error, Phase, RpcIo, rpc_error};
use crate::bridge_wake::{PendingWake, Settlement};
use echo_codex::codex_protocol::RequestId;
use echo_codex::{codex_protocol::Message, codex_rpc::RpcError};
use serde_json::json;
use std::{future::Future, task::Poll};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::Instant,
};

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Call<'_, R, W> {
    pub(super) async fn refresh_wake_time(
        &mut self,
        deadline: Instant,
        cancelled: impl Future<Output = ()>,
    ) -> Result<(), Error> {
        let text = crate::bridge_time::wake_time_context(self.time_zone.as_deref())?;
        self.append_text("developer", &text, deadline, cancelled).await
    }

    /// A Port OS text start on a held Live call (`hold_live`) first runs as an
    /// ordinary agent turn: the v3 voice never delegates a typed request
    /// itself (#591), so the voice starts once the agent has answered, with
    /// the text and the answer as the last items of its Live history.
    /// Otherwise the text is the last item of the call's Live history
    /// (`live_history`), sent with the call's creation. Appended text is only
    /// context to the voice, and a speakable append outside a voice turn is not
    /// spoken: both were measured on the Echo. The trace counts characters
    /// and never holds the text.
    /// A `realtime` (v2) call takes no initial items: the text is appended as
    /// the user's item instead, and the pin requests no reply to it.
    pub(super) fn text_turn_opened(&mut self) -> Result<(), Error> {
        let text = self.first_text.clone().ok_or(Error::Input)?;
        let chars = text.chars().count();
        if self.protocol == echo_config::LiveProtocol::Realtime {
            self.queue_text(&text, Instant::now() + std::time::Duration::from_secs(10))?;
            return self.note_turn("call.text_sent", json!({"chars": chars, "via": "append_text"}));
        }
        if self.start_agent_turn(&text)? {
            return Ok(());
        }
        self.note_turn("call.text_sent", json!({"chars": chars, "via": "initial_items"}))?;
        if !self.quiet_first_text {
            self.note_turn("call.response_requested", json!({"via": "call_start"}))?;
        }
        Ok(())
    }

    pub(super) async fn realtime_text_turn(&mut self, events: &dyn echo_media::EventChannel) -> Result<(), Error> {
        let text = self.first_text.clone().ok_or(Error::Input)?;
        let speak = !self.quiet_first_text && self.text_reply != TextReply::Hold;
        self.realtime_text(events, &text, speak).await?;
        if !self.quiet_first_text && !speak {
            self.text_reply = TextReply::Held;
        }
        Ok(())
    }

    fn note_turn(&mut self, event: &str, fields: serde_json::Value) -> Result<(), Error> {
        self.setup_trace
            .as_mut()
            .map_or(Ok(()), |trace| trace.record(event, None, fields))
    }

    pub(super) async fn append_text(
        &mut self,
        role: &str,
        text: &str,
        deadline: Instant,
        cancelled: impl Future<Output = ()>,
    ) -> Result<(), Error> {
        let params = json!({"threadId":self.thread, "role":role, "text":text});
        self.append_request("thread/realtime/appendText", params, deadline, cancelled)
            .await
    }

    async fn append_request(
        &mut self,
        method: &str,
        params: serde_json::Value,
        deadline: Instant,
        cancelled: impl Future<Output = ()>,
    ) -> Result<(), Error> {
        tokio::pin!(cancelled);
        if self.phase != Phase::Active {
            return Err(Error::Unavailable);
        }
        if Instant::now() >= deadline {
            return Err(Error::Deadline);
        }
        let id = self.io.begin_request(method, &params).map_err(rpc_error)?;
        let mut replied = false;
        let result = tokio::select! {
            biased;
            () = cancelled.as_mut() => Err(Error::Control),
            () = tokio::time::sleep_until(deadline) => Err(Error::Deadline),
            result = std::future::poll_fn(|cx| {
                // Poll both cancellation-safe IO operations with one borrower.
                // Project ready errors/closure before admitting audio even if
                // their notification arrived in the same read as the reply.
                loop {
                    let notification = std::pin::pin!(self.io.next_event()).poll(cx);
                    match notification {
                        Poll::Ready(message) => self.defer_event(message.map_err(rpc_error)?)?,
                        Poll::Pending if replied => return Poll::Ready(Ok(())),
                        Poll::Pending => match std::pin::pin!(self.io.wait_reply(&id)).poll(cx) {
                            Poll::Ready(reply) => {
                                reply.map_err(rpc_error)?;
                                replied = true;
                            }
                            Poll::Pending => return Poll::Pending,
                        },
                    }
                }
            }) => result,
        };
        self.io.cancel(&id);
        result
    }
}

/// Whether a realtime (v2) text start's reply request goes with its text.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum TextReply {
    #[default]
    Now,
    /// Hold it: the call's camera view sends its first frame first.
    Hold,
    /// The text went without it; `MediaCall::held_reply` takes it.
    Held,
}

/// A realtime text start's reply request, held so the camera view's first
/// frame is in the conversation before the model answers.
pub(crate) struct HeldReply {
    events: std::sync::Arc<dyn echo_media::EventChannel>,
    trace: Option<crate::bridge_trace::Trace>,
}

impl HeldReply {
    #[cfg(test)]
    pub(crate) fn new(
        events: std::sync::Arc<dyn echo_media::EventChannel>,
        trace: Option<crate::bridge_trace::Trace>,
    ) -> Self {
        Self { events, trace }
    }

    /// Request the reply; the trace says what it waited for. A refused send
    /// leaves the text unanswered, which the run's response timeout ends.
    pub(crate) async fn send(self, after: &'static str) {
        let event = json!({"type": "response.create"}).to_string();
        let queued = matches!(self.events.send_event(event).await, Ok(true));
        if let Some(mut trace) = self.trace {
            let fields = json!({"via": "data_channel", "after": after, "queued": queued});
            let _ = trace.record("call.response_requested", None, fields);
        }
    }
}

/// What the event loop read while a queued text waited for its reply.
enum Read {
    Event(Result<Message, RpcError>),
    Reply(Result<serde_json::Value, RpcError>),
    Late,
}

pub(super) struct QueuedText {
    pub(super) id: RequestId,
    deadline: Instant,
    screen: Option<PendingWake>,
}

impl QueuedText {
    fn settle(&mut self, outcome: Settlement) {
        if let Some(screen) = self.screen.take() {
            screen.settle(outcome);
        }
    }
}

impl Drop for QueuedText {
    fn drop(&mut self) {
        self.settle(Settlement::Cancelled);
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Call<'_, R, W> {
    /// Queue one user text without awaiting it: `next` reads its reply with
    /// the call's events, so a cancelled poll keeps both.
    fn queue_text(&mut self, text: &str, deadline: Instant) -> Result<&mut QueuedText, Error> {
        let params = json!({"threadId":self.thread, "role":"user", "text":text});
        self.queue_request("thread/realtime/appendText", &params, deadline)
    }

    /// Queue one append request the same way.
    fn queue_request(
        &mut self,
        method: &str,
        params: &serde_json::Value,
        deadline: Instant,
    ) -> Result<&mut QueuedText, Error> {
        if self.phase != Phase::Active || self.queued_text.is_some() {
            return Err(Error::Unavailable);
        }
        if Instant::now() >= deadline {
            return Err(Error::Deadline);
        }
        let id = self.io.begin_request(method, params).map_err(rpc_error)?;
        Ok(self.queued_text.insert(QueuedText {
            id,
            deadline,
            screen: None,
        }))
    }

    /// The next event. A queued text's reply is read alongside; a refusal or
    /// a missed reply drops the text and keeps the call, a transport error ends it.
    async fn next_message(&mut self) -> Result<Result<Message, RpcError>, Box<super::Event>> {
        if let Some(id) = self.agent_first.pending() {
            let read = std::future::poll_fn(|cx| {
                if let Poll::Ready(message) = std::pin::pin!(self.io.next_event()).poll(cx) {
                    return Poll::Ready(Read::Event(message));
                }
                std::pin::pin!(self.io.wait_reply(&id)).poll(cx).map(Read::Reply)
            })
            .await;
            match read {
                Read::Reply(reply) => {
                    if let Err(error) = self.agent_reply(reply) {
                        return Ok(Err(error));
                    }
                }
                Read::Event(message) => return Ok(message),
                Read::Late => {}
            }
        }
        if let Some(text) = &self.queued_text {
            let read = read_text(self.io, &text.id, text.deadline).await;
            if let Read::Event(message) = read {
                return Ok(message);
            }
            if let Some(mut text) = self.queued_text.take() {
                self.io.cancel(&text.id);
                match read {
                    Read::Reply(Ok(_)) => text.settle(Settlement::Delivered),
                    _ => text.settle(Settlement::Failed),
                }
            }
            if let Read::Reply(Err(error)) = read
                && !matches!(error, RpcError::Remote(_))
            {
                return Ok(Err(error));
            }
            // Admit the next queued screen text even if IO is otherwise idle.
            return Err(Box::new(super::Event::Other));
        }
        Ok(self.io.next_event().await)
    }
}

async fn read_text<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    io: &mut RpcIo<R, W>,
    id: &RequestId,
    deadline: Instant,
) -> Read {
    tokio::select! {
        biased;
        read = std::future::poll_fn(|cx| {
            if let Poll::Ready(message) = std::pin::pin!(io.next_event()).poll(cx) {
                return Poll::Ready(Read::Event(message));
            }
            std::pin::pin!(io.wait_reply(id)).poll(cx).map(Read::Reply)
        }) => read,
        () = tokio::time::sleep_until(deadline) => Read::Late,
    }
}

pub(crate) trait RetainedCall: crate::bridge_voice::VoicePort {
    fn refresh_wake_time(
        &mut self,
        deadline: Instant,
        cancelled: impl std::future::Future<Output = ()>,
    ) -> impl std::future::Future<Output = Result<(), Error>>;
    /// A run opens (`open`) or closes on the call. The camera view streams
    /// in the run only; a media call also traces the phase that ended.
    /// # Errors
    /// The trace write failed.
    fn run_open(&mut self, open: bool) -> impl std::future::Future<Output = Result<(), Error>> {
        crate::bridge_vision::run(open);
        std::future::ready(Ok(()))
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: echo_media::MediaPeer> RetainedCall
    for super::MediaCall<'_, R, W, P>
{
    async fn refresh_wake_time(
        &mut self,
        deadline: Instant,
        cancelled: impl std::future::Future<Output = ()>,
    ) -> Result<(), Error> {
        self.call.refresh_wake_time(deadline, cancelled).await
    }
    async fn run_open(&mut self, open: bool) -> Result<(), Error> {
        crate::bridge_vision::run(open);
        self.mark_run(open).await
    }
}

impl<'a, R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: echo_media::MediaPeer> crate::bridge_voice::VoicePort
    for super::MediaCall<'a, R, W, P>
{
    fn send(&self, frame: echo_media::PcmFrame) -> Result<(), Error> {
        Self::send(self, frame)
    }
    fn try_send(&self, frame: echo_media::PcmFrame) -> Result<bool, Error> {
        Self::try_send(self, frame)
    }
    fn uplink_ready(&self) -> impl Future<Output = ()> + use<'a, R, W, P> {
        self.send_ready()
    }
    async fn next(&mut self) -> Result<super::MediaEvent, Error> {
        Self::next(self).await
    }
    async fn ready_audio(&mut self) -> Result<Option<echo_media::PcmFrame>, Error> {
        Self::ready_audio(self).await
    }
    fn retire_audio(&mut self) {
        Self::retire_audio(self);
    }
    fn rtp_lost(&self) -> u64 {
        self.dropped_frames().lost
    }
    fn capture_format(&self, format: echo_link::PcmFormat) {
        self.realtime.captured(format);
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: echo_media::MediaPeer> super::MediaCall<'_, R, W, P> {
    pub(super) fn queue_screen_text(&mut self, pending: PendingWake, deadline: Instant) {
        match self.call.queue_text(&pending.wake.text, deadline) {
            Ok(text) => text.screen = Some(pending),
            Err(_) => pending.settle(Settlement::Failed),
        }
    }

    pub(super) fn text_pending(&self) -> bool {
        self.call.queued_text.is_some()
    }

    /// Open with the user's text and request a reply.
    pub fn open_with_text(&mut self, text: &str) {
        self.call.first_text = Some(text.to_owned());
        self.call.quiet_first_text = false;
    }

    /// Supply a context item at call start.
    pub(crate) fn open_with_context(&mut self, text: &str) {
        self.open_with_text(text);
        self.call.quiet_first_text = true;
    }

    pub(crate) fn trace_wake_started(
        &mut self,
        origin: crate::bridge_wake::WakeOrigin,
        session: Option<&str>,
    ) -> Result<(), Error> {
        if let Some(trace) = &mut self.call.setup_trace {
            let run = trace.current_run()?;
            let mut fields = json!({"origin":origin.name(),"via":"start"});
            if let Some(session) = session {
                fields["session_id"] = json!(session);
            }
            trace.record("wake.delivered", run.as_deref(), fields)?;
        }
        Ok(())
    }

    /// Trace the opened text turn once the call is live. A realtime (v2) call
    /// takes the text as the user's item and its reply request on the call's
    /// own event channel, in that order: Codex's appendText asks for no reply.
    /// A held request (`hold_text_reply`) waits for the camera view instead.
    ///
    /// # Errors
    /// No opening text, a trace failure, or an event channel that refuses a send.
    pub async fn text_turn_opened(&mut self) -> Result<(), Error> {
        match self.events() {
            Some(events) => self.call.realtime_text_turn(events.as_ref()).await,
            None => self.call.text_turn_opened(),
        }
    }

    /// Hold a realtime text start's reply request when `hold`: the call's
    /// camera view takes it (`held_reply`) and sends it after its first frame.
    pub(crate) fn hold_text_reply(&mut self, hold: bool) {
        if hold {
            self.call.text_reply = TextReply::Hold;
        }
    }

    /// The held reply request, once the text went without it.
    pub(crate) fn held_reply(&mut self) -> Option<HeldReply> {
        let events = self.events().filter(|_| self.call.text_reply == TextReply::Held)?;
        self.call.text_reply = TextReply::Now;
        let trace = self.call.setup_trace.clone();
        Some(HeldReply { events, trace })
    }

    /// The wake time and, with a screen, what it shows now: quiet context for
    /// the voice on a retained call, whose instructions are from call start.
    ///
    /// # Errors
    /// The app server's refusal, a closed call, the deadline or cancellation.
    pub async fn refresh_wake_context(
        &mut self,
        screen: Option<&str>,
        deadline: Instant,
        cancelled: impl Future<Output = ()>,
    ) -> Result<(), Error> {
        let mut text = crate::bridge_time::wake_time_context(self.call.time_zone.as_deref())?;
        if let Some(screen) = screen {
            text.push_str("\nScreen now: ");
            text.push_str(screen);
            text.push('.');
        }
        self.call.append_text("developer", &text, deadline, cancelled).await
    }
}

#[cfg(test)]
mod tests;
