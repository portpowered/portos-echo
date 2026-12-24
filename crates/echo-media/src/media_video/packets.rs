//! Access units to RTP packets (RFC 6184), timed by when each was captured.
use super::AccessUnit;
use rtc::rtp::{Packet, codec::h264::H264Payloader, header::Header, packetizer::Payloader};
use std::time::Duration;

/// The payload of a 1200-byte packet, the size webrtc-rs uses for its own tracks.
const PAYLOAD: usize = 1188;

/// One frame at 30 fps, for a unit whose capture time does not advance.
const FRAME_TICKS: u32 = 3_000;

pub(super) struct Packets {
    ssrc: u32,
    sequence: u16,
    clock: Clock,
}

impl Packets {
    pub(super) fn new(ssrc: u32) -> Self {
        Self {
            ssrc,
            sequence: rand::random(),
            clock: Clock {
                origin: (Duration::ZERO, rand::random()),
                last: None,
            },
        }
    }

    /// The unit's packets, the last one marked. Empty when it holds no picture.
    pub(super) fn of(&mut self, unit: AccessUnit, payload_type: u8) -> Vec<Packet> {
        // The payloader keeps parameter sets for the next picture: a new one per
        // unit lets nothing outlive the unit.
        let payloads = H264Payloader::default()
            .payload(PAYLOAD, &unit.data.into())
            .unwrap_or_default();
        if payloads.is_empty() {
            return Vec::new();
        }
        let timestamp = self.clock.stamp(unit.captured);
        let last = payloads.len() - 1;
        let numbered = payloads.into_iter().enumerate();
        numbered
            .map(|(index, payload)| {
                self.sequence = self.sequence.wrapping_add(1);
                Packet {
                    header: Header {
                        version: 2,
                        marker: index == last,
                        payload_type,
                        sequence_number: self.sequence,
                        timestamp,
                        ssrc: self.ssrc,
                        ..Default::default()
                    },
                    payload,
                }
            })
            .collect()
    }
}

/// Capture times as 90 kHz RTP timestamps. Each is counted from one origin, so
/// rounding never adds up and a gap in sending is a gap of the same length.
struct Clock {
    origin: (Duration, u32),
    last: Option<(Duration, u32)>,
}

impl Clock {
    fn stamp(&mut self, captured: Duration) -> u32 {
        match self.last {
            None => self.origin.0 = captured,
            // The camera's clock started again: go on from the last picture.
            Some((last, stamp)) if captured <= last => {
                self.origin = (captured, stamp.wrapping_add(FRAME_TICKS));
            }
            Some(_) => {}
        }
        let ticks = (captured.saturating_sub(self.origin.0).as_nanos() * 9 + 50_000) / 100_000;
        let ticks = u32::try_from(ticks % (1 << 32)).unwrap_or_default();
        let stamp = self.origin.1.wrapping_add(ticks);
        self.last = Some((captured, stamp));
        stamp
    }
}
