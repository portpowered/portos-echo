//! A local peer that receives the fan-out's video: it answers the subscriber's
//! offer with one send-only track in the source's codec and forwards every
//! packet with its own SSRC and the payload type it negotiated. Joining,
//! connecting, falling behind and the subscriber's own PLI or FIR ask the
//! source for a keyframe.
use super::{Fanout, peer};
use crate::{Error, PeerConfig};
use super::keyframes::asks_keyframe;
use rtc::rtp_transceiver::rtp_sender::{RTCRtpCodec, RTCRtpCodingParameters, RTCRtpEncodingParameters, RtpCodecKind};
use std::sync::Arc;
use tokio::{
    sync::{broadcast::error::RecvError, watch},
    task::JoinHandle,
    time::timeout,
};
use webrtc::{
    media_stream::{
        MediaStreamTrack,
        track_local::{TrackLocal, TrackLocalEvent, static_rtp::TrackLocalStaticRTP},
    },
    peer_connection::{PeerConnection, RTCSessionDescription},
};

/// One subscriber. Dropping it closes its peer.
pub struct Subscriber {
    connection: Arc<dyn PeerConnection>,
    task: JoinHandle<()>,
}

impl Drop for Subscriber {
    fn drop(&mut self) {
        self.task.abort();
        peer::close(&self.connection);
    }
}

impl Fanout {
    /// Answer a subscriber's offer (every candidate gathered) and forward the
    /// source's video to it. Waits up to the negotiation timeout for the
    /// source's first packet, which names the codec.
    /// # Errors
    /// `Deadline` without a source, `InvalidSdp` for an offer without a matching
    /// video codec, else the transport's category.
    pub async fn subscribe(&self, offer: &str, config: &PeerConfig) -> Result<(Subscriber, String), Error> {
        let description = RTCSessionDescription::offer(offer.to_owned()).map_err(|_| Error::InvalidSdp)?;
        let codec = self.source_codec(config).await?;
        let built = peer::build(config).await?;
        let ssrc = rand::random();
        let track = Arc::new(TrackLocalStaticRTP::new(video(&codec, ssrc)));
        let answered = async {
            let sender = built
                .connection
                .add_track(track.clone() as Arc<dyn TrackLocal>)
                .await
                .map_err(|_| Error::Transport)?;
            built
                .connection
                .set_remote_description(description)
                .await
                .map_err(|_| Error::InvalidSdp)?;
            let answer = peer::local(&built, true, config).await?;
            let parameters = sender.get_parameters().await.map_err(|_| Error::Transport)?;
            let payload = parameters
                .rtp_parameters
                .codecs
                .iter()
                .find(|candidate| candidate.rtp_codec.mime_type.eq_ignore_ascii_case(&codec.mime_type))
                .map(|candidate| candidate.payload_type)
                .ok_or(Error::InvalidSdp)?;
            Ok::<_, Error>((answer, payload))
        };
        let (answer, payload) = match answered.await {
            Ok(answered) => answered,
            Err(error) => {
                let _ = built.connection.close().await;
                return Err(error);
            }
        };
        self.request_keyframe();
        let task = tokio::spawn(forward(self.clone(), track, (ssrc, payload), built.connected));
        let subscriber = Subscriber {
            connection: built.connection,
            task,
        };
        Ok((subscriber, answer))
    }

    async fn source_codec(&self, config: &PeerConfig) -> Result<RTCRtpCodec, Error> {
        let mut codec = self.codec();
        let known = timeout(config.negotiation_timeout, codec.wait_for(Option::is_some))
            .await
            .map_err(|_| Error::Deadline)?
            .map_err(|_| Error::Closed)?;
        known.clone().ok_or(Error::Closed)
    }
}

pub(super) fn video(codec: &RTCRtpCodec, ssrc: u32) -> MediaStreamTrack {
    MediaStreamTrack::new(
        format!("camera-{ssrc}"),
        format!("video-{ssrc}"),
        "camera".into(),
        RtpCodecKind::Video,
        vec![RTCRtpEncodingParameters {
            rtp_coding_parameters: RTCRtpCodingParameters {
                ssrc: Some(ssrc),
                ..Default::default()
            },
            codec: codec.clone(),
            active: true,
            ..Default::default()
        }],
    )
}

async fn forward(
    fanout: Fanout,
    track: Arc<TrackLocalStaticRTP>,
    (ssrc, payload): (u32, u8),
    mut connected: watch::Receiver<bool>,
) {
    let mut packets = fanout.packets();
    let mut feedback = true;
    let mut connecting = true;
    loop {
        tokio::select! {
            packet = packets.recv() => match packet {
                Ok(mut packet) => {
                    packet.header.ssrc = ssrc;
                    packet.header.payload_type = payload;
                    // Before the transport is up a write fails; the next keyframe recovers.
                    let _ = track.write_rtp(packet).await;
                }
                Err(RecvError::Lagged(_)) => fanout.request_keyframe(),
                Err(RecvError::Closed) => return,
            },
            event = track.poll(), if feedback => match event {
                Some(TrackLocalEvent::OnRtcpPacket(packets)) if asks_keyframe(&packets) => fanout.request_keyframe(),
                Some(_) => {}
                None => feedback = false,
            },
            changed = connected.changed(), if connecting => {
                if changed.is_err() {
                    connecting = false;
                } else if *connected.borrow_and_update() {
                    connecting = false;
                    fanout.request_keyframe();
                }
            }
        }
    }
}
