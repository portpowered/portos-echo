// Copyright 2025 OpenAI. SPDX-License-Identifier: Apache-2.0
// Adapted from Codex voice-host at a956835; Modified by Port OS.
//! Frame-based WebRTC audio, and a camera's video RTP fanned out to local peers
//! (`rtp_fanout`). Signaling and authentication belong to the caller.
use std::{future::Future, net::IpAddr, num::NonZeroUsize, pin::Pin, sync::Arc, time::Duration};
use tokio::sync::watch;

mod media_audio;
mod media_events;
mod media_ingress;
mod media_peer;
mod media_queue;
mod media_runtime;
mod media_signal;
mod media_state;
mod media_track;
mod media_video;
mod rtp_fanout;
pub use media_peer::Peer;
pub use media_video::{AccessUnit, KeyframeWait, MAX_ACCESS_UNIT, VideoChannel, VideoSent, VideoState, VideoUplink};
/// RTP packets as the fan-out forwards them.
pub use rtc::rtp::Packet as RtpPacket;
pub use rtp_fanout::{Fanout, Feed, Line, Media, Subscriber, Upstream};

#[cfg(test)]
#[path = "media_tests/media_tests.rs"]
mod media_tests;

/// PCM16 mono, 16 kHz, twenty milliseconds.
pub type PcmFrame = [i16; 320];

/// Local interface addresses, optional STUN, and bounded resource budgets.
#[derive(Clone, Debug)]
pub struct PeerConfig {
    pub interface_allowlist: Vec<IpAddr>,
    pub allow_loopback: bool,
    pub stun_servers: Vec<String>,
    pub queue_capacity: NonZeroUsize,
    pub negotiation_timeout: Duration,
    /// Offer the camera as live video beside the audio; `None` offers audio only.
    pub video: Option<VideoUplink>,
}

impl Default for PeerConfig {
    fn default() -> Self {
        Self {
            interface_allowlist: Vec::new(),
            allow_loopback: false,
            stun_servers: Vec::new(),
            queue_capacity: NonZeroUsize::new(10).unwrap_or(NonZeroUsize::MIN),
            negotiation_timeout: Duration::from_secs(15),
            video: None,
        }
    }
}

/// Latest connection state; Closed is terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerState {
    New,
    Connecting,
    Connected,
    Failed,
    Closed,
}

/// Payload-free observations of actual transport setup transitions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupStage {
    IceConnected,
    DataChannelOpen,
}

/// Called synchronously once per stage. Must not block or reenter the peer.
pub type SetupObserver = std::sync::Arc<dyn Fn(SetupStage) -> Result<(), Error> + Send + Sync>;

/// Fixed error categories never contain native diagnostics, SDP, or PCM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidConfig,
    InvalidSdp,
    State,
    NotConnected,
    Deadline,
    Transport,
    Audio,
    Closed,
}

impl Error {
    /// The category's fixed name, for traces: never native or remote text.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::InvalidConfig => "invalid_config",
            Self::InvalidSdp => "invalid_sdp",
            Self::State => "state",
            Self::NotConnected => "not_connected",
            Self::Deadline => "deadline",
            Self::Transport => "transport",
            Self::Audio => "audio",
            Self::Closed => "closed",
        }
    }
}

/// Cumulative oldest-frame evictions, independently for each direction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DropCounts {
    pub send: u64,
    pub recv: u64,
    /// RTP packets missing from the receive sequence; never evictions.
    pub lost: u64,
}

/// Cumulative outbound audio statistics of one connection (W3C `getStats`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UplinkReport {
    /// Audio RTP packets the connection passed on for encryption and sending.
    pub rtp_sent: u64,
    /// RTCP receiver reports received about the audio stream.
    pub reports: u64,
    /// From the remote's last report: the highest sequence number it received
    /// (extended), the packets it lost, and its interarrival jitter.
    pub remote_highest: u64,
    pub remote_lost: i64,
    pub remote_jitter_ms: f64,
    /// Packets of any kind the transport sent and received.
    pub wire_sent: u64,
    pub wire_received: u64,
}

/// The `oai-events` message limit when the answer names none (RFC 8841 section 6.1),
/// and this peer's own receive limit, so also the most it ever sends in one message.
pub const DEFAULT_MAX_MESSAGE: usize = 65_536;

/// One queued event send; true when queued, false when the send buffer was full.
pub type EventFuture = Pin<Box<dyn Future<Output = Result<bool, Error>> + Send>>;

/// The next UTF-8 event the remote sent; `None` once the peer closed or failed.
pub type EventRecv = Pin<Box<dyn Future<Output = Option<String>> + Send>>;

/// Received events the peer keeps for a slow reader; the oldest goes first.
pub const RECEIVED_EVENTS: usize = 256;

/// A cloneable sender of UTF-8 events on the call's `oai-events` data channel.
/// It shares the peer's lifetime: after close or failure every send fails.
pub trait EventChannel: Send + Sync {
    /// The largest event accepted, in bytes: the answer's `a=max-message-size`
    /// (65536 when absent or zero), never above [`DEFAULT_MAX_MESSAGE`].
    fn max_message(&self) -> usize;

    /// Queue one event unless the channel's 64 KiB send buffer is full. False
    /// leaves the event with the caller; nothing queued is evicted.
    /// # Errors
    /// `NotConnected` before readiness, `InvalidConfig` for an event larger than
    /// `max_message`, `Transport` for a refused send, or the peer's failure/Closed.
    fn send_event(&self, event: String) -> EventFuture;

    /// The oldest UTF-8 event the remote sent that no reader took yet. The
    /// peer keeps the newest [`RECEIVED_EVENTS`]; binary messages are dropped.
    /// Cancellation-safe: an event leaves only with a completed receive.
    fn recv_event(&self) -> EventRecv {
        Box::pin(std::future::pending())
    }

    /// The most bytes the send buffer held just after a send since the last
    /// call, which resets it; 0 for channels that do not measure it.
    fn buffered_high(&self) -> usize {
        0
    }
}

/// Caller boundary. Configuration selects assigned IP addresses, never remote peers.
pub trait MediaPeer: Sized {
    /// The call's event channel, when this peer offers one. Audio is unaffected.
    fn events(&self) -> Option<Arc<dyn EventChannel>> {
        None
    }
    /// The call's camera uplink, when the configuration offers one.
    fn video(&self) -> Option<Arc<dyn VideoChannel>> {
        None
    }
    fn create(config: PeerConfig) -> impl Future<Output = Result<Self, Error>> + Send;
    fn offer(&self) -> impl Future<Output = Result<String, Error>> + Send;
    fn apply_answer(&self, sdp: &str) -> impl Future<Output = Result<(), Error>> + Send;
    fn states(&self) -> watch::Receiver<PeerState>;
    /// Install once, before offer. Unsupported peers reject observation.
    /// # Errors
    /// Returns State for unsupported, repeated or late installation.
    fn observe_setup(&self, observer: SetupObserver) -> Result<(), Error> {
        drop(observer);
        Err(Error::State)
    }
    /// # Errors
    /// Returns `NotConnected` before readiness, the fixed failure category, or Closed.
    fn send(&self, frame: PcmFrame) -> Result<(), Error>;
    /// Queue one frame unless the bounded sender is full. False leaves the frame
    /// with the caller, which retries after `send_ready`; nothing is evicted.
    /// # Errors
    /// The same categories as `send`.
    fn try_send(&self, frame: PcmFrame) -> Result<bool, Error> {
        self.send(frame).map(|()| true)
    }
    /// Resolve once `try_send` can accept a frame, or the peer ended.
    fn send_ready(&self) -> impl Future<Output = ()> + Send + use<Self> {
        std::future::ready(())
    }
    fn recv(&mut self) -> impl Future<Output = Result<Option<PcmFrame>, Error>> + Send;
    /// Retire queued ingress/PCM and codec history without reopening the call.
    /// Cancellation retains the pending acknowledgement for the next invocation.
    /// # Errors
    /// Unsupported peers return State; failed/closed peers retain their error.
    fn reset_receive(&mut self) -> impl Future<Output = Result<(), Error>> + Send {
        async { Err(Error::State) }
    }
    fn dropped_frames(&self) -> DropCounts;
    /// Cumulative RTP packets written to the outbound track.
    fn sent_packets(&self) -> u64 {
        0
    }
    /// While on, the sender encodes a frame of digital silence (never the
    /// microphone) every 20 ms it is given none, so the outbound RTP timing
    /// stays continuous with real time between a retained call's runs.
    fn keep_alive(&self, on: bool) {
        let _ = on;
    }
    /// The outbound audio as the connection last saw it, with the remote's
    /// RTCP receiver reports about it; `None` for peers without statistics.
    fn uplink_report(&self) -> impl Future<Output = Option<UplinkReport>> + Send {
        std::future::ready(None)
    }
    fn close(&mut self) -> impl Future<Output = Result<(), Error>> + Send;
    /// A fresh peer with this one's configuration and the given setup
    /// observer, with its offer, made on a task so a dropped poll keeps it.
    /// This peer is unchanged. `None` for peers that cannot renew.
    fn renew(&self, observer: Option<SetupObserver>) -> Option<Renewal<Self>> {
        drop(observer);
        None
    }
}

/// A renewed peer and its offer (`MediaPeer::renew`).
pub type Renewal<P> = tokio::task::JoinHandle<Result<(P, String), Error>>;
