//! The client peer to a remote camera: it offers to receive the camera's media
//! with every candidate gathered, applies the camera's answer and pushes the
//! video RTP into a [`Feed`]. It sends no media and decodes nothing; other
//! received media is drained and dropped.
use super::{Feed, peer};
use crate::{Error, PeerConfig};
use rtc::{
    rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication,
    rtp_transceiver::{RTCRtpTransceiverDirection, RTCRtpTransceiverInit, rtp_sender::RtpCodecKind},
};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
};
use webrtc::{
    media_stream::track_remote::{TrackRemote, TrackRemoteEvent},
    peer_connection::{PeerConnection, RTCSessionDescription},
};

/// A media section's kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Media {
    Video,
    Audio,
}

/// One media section of the offer, in the camera's order: received, or inactive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    pub media: Media,
    pub receive: bool,
}

/// One session with the camera. Dropping it closes the peer.
pub struct Upstream {
    connection: Arc<dyn PeerConnection>,
    tracks: Mutex<Option<mpsc::UnboundedReceiver<Arc<dyn TrackRemote>>>>,
    forwarding: Mutex<Option<tokio::task::JoinHandle<()>>>,
    ended: watch::Receiver<bool>,
}

impl Upstream {
    /// A new peer and its full offer (every candidate gathered).
    /// # Errors
    /// `InvalidConfig` for a bad configuration or no lines, else the transport's category.
    pub async fn offer(config: &PeerConfig, lines: &[Line]) -> Result<(Self, String), Error> {
        if lines.is_empty() {
            return Err(Error::InvalidConfig);
        }
        let built = peer::build(config).await?;
        for line in lines {
            if add(&*built.connection, *line).await.is_err() {
                let _ = built.connection.close().await;
                return Err(Error::Transport);
            }
        }
        let offer = match peer::local(&built, false, config).await {
            Ok(offer) => offer,
            Err(error) => {
                let _ = built.connection.close().await;
                return Err(error);
            }
        };
        let upstream = Self {
            connection: built.connection,
            tracks: Mutex::new(Some(built.tracks)),
            forwarding: Mutex::new(None),
            ended: built.ended,
        };
        Ok((upstream, offer))
    }

    /// True for good once the camera's connection failed, disconnected or closed.
    #[must_use]
    pub fn ended(&self) -> watch::Receiver<bool> {
        self.ended.clone()
    }

    /// Apply the camera's answer and forward its video into `feed` from its
    /// first packet. Keyframe requests on the feed go to the camera as PLI.
    /// # Errors
    /// `InvalidSdp` for an answer that does not parse or apply; `State` when attached twice.
    pub async fn attach(&self, answer: &str, feed: Feed) -> Result<(), Error> {
        let description = RTCSessionDescription::answer(answer.to_owned()).map_err(|_| Error::InvalidSdp)?;
        let tracks = self.tracks.lock().unwrap_or_else(PoisonError::into_inner).take();
        let mut tracks = tracks.ok_or(Error::State)?;
        self.connection
            .set_remote_description(description)
            .await
            .map_err(|_| Error::InvalidSdp)?;
        let task = tokio::spawn(async move {
            let mut running = JoinSet::new();
            while let Some(track) = tracks.recv().await {
                if track.kind().await == RtpCodecKind::Video {
                    running.spawn(forward(track, feed.clone()));
                } else {
                    running.spawn(drain(track));
                }
            }
            while running.join_next().await.is_some() {}
        });
        *self.forwarding.lock().unwrap_or_else(PoisonError::into_inner) = Some(task);
        Ok(())
    }
}

impl Drop for Upstream {
    fn drop(&mut self) {
        if let Some(task) = self.forwarding.lock().unwrap_or_else(PoisonError::into_inner).take() {
            task.abort();
        }
        peer::close(&self.connection);
    }
}

/// One media section. webrtc-rs adds no inactive transceiver, so an inactive
/// line is added receiving, then turned inactive.
async fn add(connection: &dyn PeerConnection, line: Line) -> webrtc::error::Result<()> {
    let kind = match line.media {
        Media::Video => RtpCodecKind::Video,
        Media::Audio => RtpCodecKind::Audio,
    };
    let init = RTCRtpTransceiverInit {
        direction: RTCRtpTransceiverDirection::Recvonly,
        ..Default::default()
    };
    let transceiver = connection.add_transceiver_from_kind(kind, Some(init)).await?;
    if !line.receive {
        transceiver.set_direction(RTCRtpTransceiverDirection::Inactive).await?;
    }
    Ok(())
}

async fn forward(track: Arc<dyn TrackRemote>, feed: Feed) {
    let Some(ssrc) = track.ssrcs().await.first().copied() else {
        return;
    };
    if let Some(codec) = track.codec(ssrc).await {
        feed.set_codec(codec);
    }
    let mut keyframes = feed.keyframes();
    // A new source starts its subscribers on a keyframe.
    keyframes.mark_changed();
    loop {
        tokio::select! {
            event = track.poll() => match event {
                Some(TrackRemoteEvent::OnRtpPacket(packet)) => {
                    if !feed.push(packet) {
                        return;
                    }
                }
                Some(_) => {}
                None => return,
            },
            changed = keyframes.changed() => {
                if changed.is_err() || feed.superseded() {
                    return;
                }
                let request = PictureLossIndication { sender_ssrc: 0, media_ssrc: ssrc };
                let _ = track.write_rtcp(vec![Box::new(request)]).await;
            }
        }
    }
}

async fn drain(track: Arc<dyn TrackRemote>) {
    while track.poll().await.is_some() {}
}
