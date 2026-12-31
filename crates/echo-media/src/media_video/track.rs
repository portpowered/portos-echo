//! The H.264 track and the task that writes its packets.
use super::{Lane, packets::Packets};
use crate::{Error, rtp_fanout};
use rtc::{
    interceptor::{NackResponderBuilder, Registry, Slot},
    rtp_transceiver::rtp_sender::{RTCPFeedback, RTCRtpCodec, RTCRtpCodecParameters, RtpCodecKind},
};
use std::sync::Arc;
use webrtc::{
    media_stream::track_local::{TrackLocal, static_rtp::TrackLocalStaticRTP},
    peer_connection::MediaEngine,
};

/// Packets kept to send again: over two seconds at 1 Mbps. A power of two.
const RESEND: u16 = 256;

/// Constrained Baseline, level 3.1, non-interleaved.
fn codec() -> RTCRtpCodec {
    let feedback = [("nack", ""), ("nack", "pli"), ("ccm", "fir")];
    RTCRtpCodec {
        mime_type: "video/H264".into(),
        clock_rate: 90_000,
        channels: 0,
        sdp_fmtp_line: "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f".into(),
        rtcp_feedback: feedback
            .map(|(typ, parameter)| RTCPFeedback {
                typ: typ.into(),
                parameter: parameter.into(),
            })
            .into(),
    }
}

/// Let the connection send H.264, and resend a packet the remote reports lost
/// (NACK) from the last [`RESEND`] rather than need a keyframe for it.
pub(crate) fn register(registry: Registry, media: &mut MediaEngine) -> Result<Registry, Error> {
    let codec = RTCRtpCodecParameters {
        rtp_codec: codec(),
        payload_type: 102,
    };
    media
        .register_codec(codec, RtpCodecKind::Video)
        .map_err(|_| Error::Transport)?;
    let resend = NackResponderBuilder::new().with_size(RESEND).build();
    Ok(registry.with(Slot::NackResponder, resend))
}

pub(crate) fn track(lane: &Lane) -> Arc<TrackLocalStaticRTP> {
    // Its own media stream: a receiver must not hold audio back to match the picture.
    Arc::new(TrackLocalStaticRTP::new(rtp_fanout::video(&codec(), lane.ssrc)))
}

/// Send the queued units until the peer ends. A failed write loses one packet,
/// never the call: the remote asks for a keyframe.
pub(crate) async fn run(lane: Arc<Lane>, track: Arc<TrackLocalStaticRTP>) {
    let mut packets = Packets::new(lane.ssrc);
    while let Some(unit) = lane.queue.pop().await {
        let Some(Some(payload_type)) = lane.answer.get() else {
            continue;
        };
        for packet in packets.of(unit, *payload_type) {
            let Ok(permit) = lane.window.acquire().await else {
                return;
            };
            // `Lane::passed` gives it back once the connection took the packet.
            permit.forget();
            if track.write_rtp(packet).await.is_err() {
                lane.passed();
            }
        }
    }
}
