//! The connections owner's requests on the call's IO (MCP connections Task 7).
//! A request starts without waiting; `next` reads its reply with the call's
//! events and yields it as [`Event::ConnectionReply`], so a dropped poll keeps
//! both. Codex's login completion has no thread; only the server the owner
//! waits for comes through, as [`Event::ConnectLogin`].
use super::super::{Call, Error, Event, Phase, rpc_error};
use echo_codex::{
    codex_protocol::{Message, RequestId},
    codex_rpc::RpcError,
};
use serde_json::Value;
use std::{future::Future, task::Poll};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::Instant,
};

#[derive(Default)]
pub(in crate::bridge_codex) struct Owned {
    pub(in crate::bridge_codex) request: Option<(RequestId, Instant)>,
    login: Option<String>,
}

enum Read {
    Message(Result<Result<Message, RpcError>, Box<Event>>),
    Reply(Result<Value, RpcError>),
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Call<'_, R, W> {
    fn begin_owned(&mut self, method: &str, params: &Value, deadline: Instant) -> Result<(), Error> {
        if self.phase != Phase::Active || self.owned.request.is_some() {
            return Err(Error::Unavailable);
        }
        let id = self.io.begin_request(method, params).map_err(rpc_error)?;
        self.owned.request = Some((id, deadline));
        Ok(())
    }

    /// The next message, or the owner's reply as an event.
    pub(in crate::bridge_codex) async fn next_owned(&mut self) -> Result<Result<Message, RpcError>, Box<Event>> {
        let Some((id, deadline)) = self.owned.request.clone() else {
            return if self.queued_text.is_some() || self.agent_first.pending().is_some() {
                Box::pin(self.next_message()).await
            } else {
                Ok(self.io.next_event().await)
            };
        };
        // A queued text's own deadline is checked whenever its read is polled.
        let wake = self
            .queued_text
            .as_ref()
            .map_or(deadline, |queued| deadline.min(queued.deadline));
        let read = tokio::select! {
            biased;
            read = std::future::poll_fn(|cx| {
                if let Poll::Ready(message) = std::pin::pin!(self.next_message()).poll(cx) {
                    return Poll::Ready(Read::Message(message));
                }
                std::pin::pin!(self.io.wait_reply(&id)).poll(cx).map(Read::Reply)
            }) => Some(read),
            () = tokio::time::sleep_until(wake) => None,
        };
        match read {
            Some(Read::Message(message)) => message,
            Some(Read::Reply(reply)) => {
                self.io.cancel(&id);
                self.owned.request = None;
                Err(Box::new(Event::ConnectionReply(reply.map_err(rpc_error))))
            }
            None if Instant::now() >= deadline => {
                self.io.cancel(&id);
                self.owned.request = None;
                Err(Box::new(Event::ConnectionReply(Err(Error::Deadline))))
            }
            None => Box::pin(self.next_message()).await,
        }
    }

    pub(in crate::bridge_codex) fn login_completed(&mut self, params: &Value) -> Event {
        let name = params["name"].as_str();
        if name.is_none() || self.owned.login.as_deref() != name {
            return Event::Other;
        }
        Event::ConnectLogin {
            name: self.owned.login.take().unwrap_or_default(),
            success: params["success"].as_bool() == Some(true),
        }
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: echo_media::MediaPeer> super::super::MediaCall<'_, R, W, P> {
    /// Start the connections owner's request; its reply comes back from `next`.
    pub(crate) fn begin_connection_request(
        &mut self,
        method: &str,
        params: &Value,
        deadline: Instant,
    ) -> Result<(), Error> {
        self.call.begin_owned(method, params, deadline)
    }

    /// Route this server's login completion to `next`; `None` stops.
    pub(crate) fn await_login(&mut self, name: Option<String>) {
        self.call.owned.login = name;
    }
}
