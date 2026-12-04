//! The connections owner's traffic on this call (MCP connections Task 7):
//! its requests start here without waiting, and their replies and Codex's
//! login completion come back from the call's own event loop.
use super::{Event, ToolSession};
use crate::bridge_connections::{ConnectionDriver, Outgoing};
use echo_agent_api::ToolHost;
use echo_media::MediaPeer;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::{Duration, Instant},
};

/// A reload may start servers, and a login may register a client first.
const REQUEST_WAIT: Duration = Duration::from_secs(30);

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: MediaPeer, H: ToolHost + 'static> ToolSession<'_, '_, R, W, P, H> {
    pub(super) fn forward(&mut self, outgoing: Outgoing) {
        match outgoing {
            Outgoing::Request { method, params } => {
                let started = self
                    .port
                    .begin_connection_request(&method, &params, Instant::now() + REQUEST_WAIT);
                if let (Err(error), Some(connections)) = (started, &mut self.connections) {
                    connections.reply(Err(error));
                }
            }
            Outgoing::Login(name) => self.port.await_login(name),
        }
    }

    pub(super) fn connection_event(&mut self, event: Event) {
        let Some(connections) = &mut self.connections else {
            return;
        };
        match event {
            Event::ConnectLogin { name, success } => connections.login_completed(name, success),
            Event::ConnectionReply(result) => connections.reply(result),
            _ => (),
        }
    }
}

/// The owner's next request for the call; pending without connections.
pub(super) async fn step(connections: &mut Option<ConnectionDriver>) -> Outgoing {
    match connections {
        Some(connections) => connections.next().await,
        None => std::future::pending().await,
    }
}
