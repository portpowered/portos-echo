//! One remote camera's video RTP, forwarded without decoding to any number of
//! local peers (an SFU of one source). A [`Feed`] pushes the source's packets;
//! a newer feed takes over at its first packet, so renewing the source keeps
//! every subscriber's stream continuous (sequence numbers and timestamps are
//! rewritten across the swap). Subscribers are webrtc-rs peers
//! ([`Fanout::subscribe`]); other readers tap the packets ([`Fanout::packets`]).
//! Any reader may ask the source for a keyframe.
use rtc::{rtp, rtp_transceiver::rtp_sender::RTCRtpCodec};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::{broadcast, watch};

mod keyframes;
pub(crate) mod peer;
mod subscriber;
mod upstream;

pub(crate) use keyframes::asks_keyframe;
pub use subscriber::Subscriber;
pub(crate) use subscriber::video;
pub use upstream::{Line, Media, Upstream};

#[cfg(test)]
mod tests;

/// Packets a slow subscriber may fall behind before it skips to a keyframe.
const BACKLOG: usize = 512;
/// The timestamp step across a source swap: one frame at 30 fps, 90 kHz.
const SWAP_TICKS: u32 = 3000;

/// The forwarding point of one source. Clones share it.
#[derive(Clone)]
pub struct Fanout {
    core: Arc<Core>,
}

struct Core {
    packets: broadcast::Sender<rtp::Packet>,
    codec: watch::Sender<Option<RTCRtpCodec>>,
    keyframes: watch::Sender<u64>,
    /// The generation of the feed being forwarded; 0 before any packet.
    active: watch::Sender<u64>,
    clock: Mutex<Clock>,
}

#[derive(Default)]
struct Clock {
    issued: u64,
    generation: u64,
    seq_offset: u16,
    ts_offset: u32,
    last: Option<(u16, u32)>,
}

impl Default for Fanout {
    fn default() -> Self {
        Self {
            core: Arc::new(Core {
                packets: broadcast::channel(BACKLOG).0,
                codec: watch::channel(None).0,
                keyframes: watch::channel(0).0,
                active: watch::channel(0).0,
                clock: Mutex::default(),
            }),
        }
    }
}

impl Fanout {
    fn clock(&self) -> MutexGuard<'_, Clock> {
        self.core.clock.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A new source for this fan-out. It replaces the current one at its first packet.
    #[must_use]
    pub fn feed(&self) -> Feed {
        let mut clock = self.clock();
        clock.issued += 1;
        Feed {
            fanout: self.clone(),
            generation: clock.issued,
        }
    }

    /// Ask the source for a keyframe (a subscriber joined or lost packets).
    pub fn request_keyframe(&self) {
        self.core.keyframes.send_modify(|count| *count += 1);
    }

    /// Keyframe requests so far.
    #[must_use]
    pub fn keyframe_requests(&self) -> u64 {
        *self.core.keyframes.borrow()
    }

    /// The forwarded packets, for a reader that is not a peer: the source's
    /// payload, rewritten sequence numbers and timestamps, the source's SSRC
    /// and payload type.
    #[must_use]
    pub fn packets(&self) -> broadcast::Receiver<rtp::Packet> {
        self.core.packets.subscribe()
    }

    /// Completes once no packet has been forwarded for `silence`, counted
    /// from the call: the source went quiet.
    pub async fn silent(&self, silence: std::time::Duration) {
        let mut packets = self.packets();
        loop {
            match tokio::time::timeout(silence, packets.recv()).await {
                Ok(Ok(_) | Err(broadcast::error::RecvError::Lagged(_))) => {}
                Ok(Err(broadcast::error::RecvError::Closed)) | Err(_) => return,
            }
        }
    }

    /// The generation of the feed being forwarded ([`Feed::generation`]).
    #[must_use]
    pub fn active(&self) -> watch::Receiver<u64> {
        self.core.active.subscribe()
    }

    /// The source's video codec, once its first packet arrived.
    #[must_use]
    pub fn codec(&self) -> watch::Receiver<Option<RTCRtpCodec>> {
        self.core.codec.subscribe()
    }
}

/// One source's side of a [`Fanout`].
#[derive(Clone)]
pub struct Feed {
    fanout: Fanout,
    generation: u64,
}

impl Feed {
    /// Orders feeds: the larger replaces the smaller.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// A newer feed has taken over; this one's packets are dropped.
    #[must_use]
    pub fn superseded(&self) -> bool {
        self.fanout.clock().generation > self.generation
    }

    /// The source's codec, as its track negotiated it.
    pub fn set_codec(&self, codec: RTCRtpCodec) {
        self.fanout.core.codec.send_replace(Some(codec));
    }

    /// Keyframe requests: the count changes on every request.
    #[must_use]
    pub fn keyframes(&self) -> watch::Receiver<u64> {
        self.fanout.core.keyframes.subscribe()
    }

    /// Forward one packet; false once a newer feed has taken over.
    pub fn push(&self, mut packet: rtp::Packet) -> bool {
        let mut clock = self.fanout.clock();
        if self.generation < clock.generation {
            return false;
        }
        let header = &mut packet.header;
        if self.generation > clock.generation {
            clock.generation = self.generation;
            (clock.seq_offset, clock.ts_offset) = clock.last.map_or((0, 0), |(seq, ts)| {
                (
                    seq.wrapping_add(1).wrapping_sub(header.sequence_number),
                    ts.wrapping_add(SWAP_TICKS).wrapping_sub(header.timestamp),
                )
            });
            self.fanout.core.active.send_replace(self.generation);
        }
        header.sequence_number = header.sequence_number.wrapping_add(clock.seq_offset);
        header.timestamp = header.timestamp.wrapping_add(clock.ts_offset);
        clock.last = Some((header.sequence_number, header.timestamp));
        drop(clock);
        // No reader is not an error: the packet is simply not needed.
        let _ = self.fanout.core.packets.send(packet);
        true
    }
}
