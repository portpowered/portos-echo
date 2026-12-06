//! Bounded appendText operations on the existing call and event owner.
mod owned;
pub(super) use owned::Owned;

use super::{Call, Error, Phase, rpc_error};
use echo_codex::{codex_protocol::Message, codex_rpc::RpcError};
use serde_json::json;
use std::{future::Future, task::Poll};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::Instant,
};

/// What a text start asks the voice to say: its reply to the typed text.
pub(super) const TEXT_REPLY_CUE: &str = concat!(
    "The user typed their last message instead of speaking it. ",
    "Answer that message out loud now, as if they had said it. Do not read this note aloud."
);

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Call<'_, R, W> {
    pub(super) async fn refresh_wake_time(
        &mut self,
        deadline: Instant,
        cancelled: impl Future<Output = ()>,
    ) -> Result<(), Error> {
        let text = crate::bridge_voice::wake_time_context(self.time_zone.as_deref())?;
        self.append_text("developer", &text, deadline, cancelled).await
    }

    pub(super) async fn append_text(
        &mut self,
        role: &str,
        text: &str,
        deadline: Instant,
        cancelled: impl Future<Output = ()>,
    ) -> Result<(), Error> {
        let params = json!({"threadId":self.thread, "role":role, "text":text});
        self.realtime_request("thread/realtime/appendText", &params, deadline, cancelled)
            .await
    }

    /// A text start's first turn. Appended text is only context to the
    /// realtime v3 voice (`session.context.append`): it answers what it hears,
    /// so typed text with silence on the uplink never gets a reply. After the
    /// text, the call asks the voice to speak (`appendSpeech`: v3's speakable
    /// channel; v2's item and `response.create`). The trace counts characters.
    pub(super) async fn begin_text_turn(&mut self, text: &str, deadline: Instant) -> Result<(), Error> {
        self.append_text("user", text, deadline, std::future::pending()).await?;
        self.note_turn("call.text_sent", json!({"chars": text.chars().count()}))?;
        let params = json!({"threadId":self.thread, "text":TEXT_REPLY_CUE});
        self.realtime_request(
            "thread/realtime/appendSpeech",
            &params,
            deadline,
            std::future::pending(),
        )
        .await?;
        self.note_turn("call.response_requested", json!({}))
    }

    fn note_turn(&mut self, event: &str, fields: serde_json::Value) -> Result<(), Error> {
        self.setup_trace
            .as_mut()
            .map_or(Ok(()), |trace| trace.record(event, None, fields))
    }

    async fn realtime_request(
        &mut self,
        method: &str,
        params: &serde_json::Value,
        deadline: Instant,
        cancelled: impl Future<Output = ()>,
    ) -> Result<(), Error> {
        tokio::pin!(cancelled);
        if self.phase != Phase::Active {
            return Err(Error::Unavailable);
        }
        let id = self.io.begin_request(method, params).map_err(rpc_error)?;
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

/// What the event loop read while a queued text waited for its reply.
enum Read {
    Event(Result<Message, RpcError>),
    Reply(Result<serde_json::Value, RpcError>),
    Late,
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Call<'_, R, W> {
    /// Queue one user text without awaiting it: `next` reads its reply with
    /// the call's events, so a cancelled poll keeps both.
    pub(super) fn queue_text(&mut self, text: &str, deadline: Instant) -> Result<(), Error> {
        if self.phase != Phase::Active || self.queued_text.is_some() {
            return Err(Error::Unavailable);
        }
        if Instant::now() >= deadline {
            return Err(Error::Deadline);
        }
        let params = json!({"threadId":self.thread, "role":"user", "text":text});
        let id = self
            .io
            .begin_request("thread/realtime/appendText", &params)
            .map_err(rpc_error)?;
        self.queued_text = Some((id, deadline));
        Ok(())
    }

    /// The next event. A queued text's reply is read alongside; a refusal or
    /// a missed reply drops the text and keeps the call, a transport error ends it.
    pub(super) async fn next_message(&mut self) -> Result<Message, RpcError> {
        if let Some((id, deadline)) = self.queued_text.clone() {
            let read = tokio::select! {
                biased;
                read = std::future::poll_fn(|cx| {
                    if let Poll::Ready(message) = std::pin::pin!(self.io.next_event()).poll(cx) {
                        return Poll::Ready(Read::Event(message));
                    }
                    std::pin::pin!(self.io.wait_reply(&id)).poll(cx).map(Read::Reply)
                }) => read,
                () = tokio::time::sleep_until(deadline) => Read::Late,
            };
            match read {
                Read::Event(message) => return message,
                Read::Reply(Err(error)) if !matches!(error, RpcError::Remote(_)) => {
                    self.queued_text = None;
                    return Err(error);
                }
                Read::Reply(_) | Read::Late => {
                    self.io.cancel(&id);
                    self.queued_text = None;
                }
            }
        }
        self.io.next_event().await
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: echo_media::MediaPeer> super::MediaCall<'_, R, W, P> {
    /// A Port OS text start's first turn: its text, then a request for the reply.
    pub(crate) async fn append_endpoint_text(&mut self, text: &str, deadline: Instant) -> Result<(), Error> {
        self.call.begin_text_turn(text, deadline).await
    }

    /// The wake time and, with a screen, what it shows now: quiet context for
    /// the voice on a retained call, whose instructions are from call start.
    pub(crate) async fn refresh_wake_context(
        &mut self,
        screen: Option<&str>,
        deadline: Instant,
        cancelled: impl Future<Output = ()>,
    ) -> Result<(), Error> {
        let mut text = crate::bridge_voice::wake_time_context(self.call.time_zone.as_deref())?;
        if let Some(screen) = screen {
            text.push_str("\nScreen now: ");
            text.push_str(screen);
            text.push('.');
        }
        self.call.append_text("developer", &text, deadline, cancelled).await
    }

    /// Queue a screen action's text on the running call (design 4.4).
    pub(crate) fn queue_endpoint_text(&mut self, text: &str, deadline: Instant) -> Result<(), Error> {
        self.call.queue_text(text, deadline)
    }

    /// The last queued text still waits for its reply.
    pub(crate) fn text_pending(&self) -> bool {
        self.call.queued_text.is_some()
    }
}

#[cfg(test)]
mod tests;
