//! Bounded UTF-8 sends on the call's `oai-events` data channel. Audio is untouched.
use crate::{DEFAULT_MAX_MESSAGE, Error, EventChannel, EventFuture, PeerState, media_state::Shared};
use std::sync::{Arc, atomic::Ordering};

/// The peer's channel handle; it holds the shared state, never the connection.
pub(crate) struct Events(pub(crate) Arc<Shared>);

impl EventChannel for Events {
    fn max_message(&self) -> usize {
        self.0.max_message.load(Ordering::Acquire)
    }

    fn send_event(&self, event: String) -> EventFuture {
        let shared = self.0.clone();
        Box::pin(async move {
            shared.check()?;
            if *shared.state.borrow() != PeerState::Connected {
                return Err(Error::NotConnected);
            }
            if event.len() > shared.max_message.load(Ordering::Acquire) {
                return Err(Error::InvalidConfig);
            }
            let channel = shared
                .events
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
                .ok_or(Error::NotConnected)?;
            // Fails fast when the 64 KiB send buffer is full; a lone message
            // up to the negotiated limit is still admitted onto an empty one.
            match channel.try_send_text(&event).await {
                Ok(()) => {
                    if let Ok(queued) = channel.outstanding_bytes().await {
                        shared.buffered_high.fetch_max(queued, Ordering::Relaxed);
                    }
                    Ok(true)
                }
                Err(webrtc::error::Error::ErrSendBufferFull) => Ok(false),
                Err(_) => {
                    shared.check()?;
                    Err(Error::Transport)
                }
            }
        })
    }

    fn recv_event(&self) -> crate::EventRecv {
        let shared = self.0.clone();
        Box::pin(async move { shared.remote_events.pop().await })
    }

    fn buffered_high(&self) -> usize {
        self.0.buffered_high.swap(0, Ordering::Relaxed)
    }
}

/// The answer's `a=max-message-size`, capped at this peer's own limit. Absent
/// or zero (no limit) is the RFC 8841 default; an unparsable value is refused.
pub(crate) fn max_message(value: Option<&str>) -> Result<usize, Error> {
    let Some(text) = value else {
        return Ok(DEFAULT_MAX_MESSAGE);
    };
    match text.trim().parse::<u64>().map_err(|_| Error::InvalidSdp)? {
        0 => Ok(DEFAULT_MAX_MESSAGE),
        size => Ok(usize::try_from(size).map_or(DEFAULT_MAX_MESSAGE, |size| size.min(DEFAULT_MAX_MESSAGE))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MediaPeer, Peer};

    #[test]
    fn answer_limit_defaults_caps_and_refuses_garbage() {
        assert_eq!(max_message(None), Ok(65_536));
        assert_eq!(max_message(Some("0")), Ok(65_536));
        assert_eq!(max_message(Some("16384")), Ok(16_384));
        assert_eq!(max_message(Some("262144")), Ok(65_536));
        assert_eq!(max_message(Some("lots")), Err(Error::InvalidSdp));
    }

    #[tokio::test]
    async fn events_refuse_before_readiness_and_oversize_once_connected() {
        let peer = Peer::controlled();
        let events = peer.events().unwrap();
        assert_eq!(events.max_message(), 65_536);
        assert_eq!(events.send_event("{}".into()).await, Err(Error::NotConnected));
        peer.shared.state.send_replace(PeerState::Connected);
        peer.shared.max_message.store(8, Ordering::Release);
        assert_eq!(events.send_event("123456789".into()).await, Err(Error::InvalidConfig));
        // Connected but without a channel (the controlled peer has none).
        assert_eq!(events.send_event("12345678".into()).await, Err(Error::NotConnected));
        peer.shared.close();
        assert_eq!(events.send_event("{}".into()).await, Err(Error::Closed));
    }

    #[tokio::test]
    async fn received_events_leave_oldest_first_until_the_peer_ends() {
        let peer = Peer::controlled();
        let events = peer.events().unwrap();
        for event in ["a", "b"] {
            peer.shared.remote_events.push(event.into());
        }
        assert_eq!(events.recv_event().await.as_deref(), Some("a"));
        assert_eq!(events.recv_event().await.as_deref(), Some("b"));
        peer.shared.close();
        assert_eq!(events.recv_event().await, None);
    }
}
