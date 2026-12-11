//! The fan-out in-process: a fake camera peer that answers the upstream's offer
//! and sends one marked packet burst per keyframe request, and fake page peers
//! that subscribe. Loopback only; waits are deadlines, never sleeps.
use super::{Fanout, Line, Media, Upstream, keyframes::asks_keyframe, peer};
use crate::PeerConfig;
use rtc::{
    rtp::{self, header::Header},
    rtp_transceiver::{RTCRtpTransceiverDirection, RTCRtpTransceiverInit, rtp_sender::RtpCodecKind},
};
use std::{
    net::{IpAddr, Ipv4Addr},
    sync::Arc,
    time::Duration,
};
use tokio::{task::JoinHandle, time::timeout};
use webrtc::{
    media_stream::{
        track_local::{TrackLocal, TrackLocalEvent, static_rtp::TrackLocalStaticRTP},
        track_remote::TrackRemoteEvent,
    },
    peer_connection::{PeerConnection, RTCSessionDescription},
};

const DEADLINE: Duration = Duration::from_secs(10);

fn config() -> PeerConfig {
    PeerConfig {
        interface_allowlist: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
        allow_loopback: true,
        ..PeerConfig::default()
    }
}

fn packet(seq: u16, ts: u32) -> rtp::Packet {
    rtp::Packet {
        header: Header {
            version: 2,
            sequence_number: seq,
            timestamp: ts,
            ..Default::default()
        },
        payload: vec![0].into(),
    }
}

#[test]
fn a_newer_feed_takes_over_at_its_first_packet_with_continuous_numbering() {
    let fanout = Fanout::default();
    let mut tap = fanout.packets();
    let (old, new) = (fanout.feed(), fanout.feed());
    assert!(old.push(packet(100, 9000)));
    assert!(old.push(packet(101, 12_000)));
    assert!(!old.superseded());
    assert!(new.push(packet(7, 50)));
    assert!(old.superseded());
    assert!(!old.push(packet(102, 15_000)), "the old feed's packets are dropped");
    let numbered: Vec<_> = std::iter::from_fn(|| tap.try_recv().ok())
        .map(|p| (p.header.sequence_number, p.header.timestamp))
        .collect();
    assert_eq!(numbered, [(100, 9000), (101, 12_000), (102, 15_000)]);
    assert_eq!(*fanout.active().borrow(), new.generation());
    let before = fanout.keyframe_requests();
    let keyframes = new.keyframes();
    fanout.request_keyframe();
    assert!(keyframes.has_changed().unwrap());
    assert_eq!(fanout.keyframe_requests(), before + 1);
}

/// A camera: answers with one VP8 track and sends three packets marked `tag`
/// once connected and for every PLI or FIR it receives.
async fn camera(offer: &str, tag: u8) -> (Arc<dyn PeerConnection>, String, JoinHandle<()>) {
    let built = peer::build(&config()).await.unwrap();
    let description = RTCSessionDescription::offer(offer.to_owned()).unwrap();
    built.connection.set_remote_description(description).await.unwrap();
    let codec = rtc::rtp_transceiver::rtp_sender::RTCRtpCodec {
        mime_type: "video/VP8".into(),
        clock_rate: 90_000,
        ..Default::default()
    };
    let ssrc = 0x0C0F_FEE0 + u32::from(tag);
    let track = Arc::new(TrackLocalStaticRTP::new(super::subscriber::video(&codec, ssrc)));
    let sender = built
        .connection
        .add_track(track.clone() as Arc<dyn TrackLocal>)
        .await
        .unwrap();
    let answer = peer::local(&built, true, &config()).await.unwrap();
    let parameters = sender.get_parameters().await.unwrap();
    let codecs = parameters.rtp_parameters.codecs.iter();
    let payload = codecs
        .filter(|c| c.rtp_codec.mime_type == codec.mime_type)
        .map(|c| c.payload_type)
        .next()
        .unwrap();
    let mut connected = built.connected;
    let sends = tokio::spawn(async move {
        let mut seq = 0u16;
        let burst = async |seq: &mut u16| {
            for _ in 0..3 {
                *seq = seq.wrapping_add(1);
                let mut marked = packet(*seq, u32::from(*seq) * 3000);
                marked.header.ssrc = ssrc;
                marked.header.payload_type = payload;
                marked.payload = vec![tag].into();
                let _ = track.write_rtp(marked).await;
            }
        };
        // Like a camera, it starts sending once connected.
        if connected.wait_for(|up| *up).await.is_ok() {
            burst(&mut seq).await;
        }
        while let Some(event) = track.poll().await {
            if let TrackLocalEvent::OnRtcpPacket(feedback) = event
                && asks_keyframe(&feedback)
            {
                burst(&mut seq).await;
            }
        }
    });
    (built.connection, answer, sends)
}

/// A page: offers to receive video and reads the marks of what arrives.
struct Page {
    built: peer::Built,
    track: Option<Arc<dyn webrtc::media_stream::track_remote::TrackRemote>>,
}

impl Page {
    async fn offer() -> (Self, String) {
        let built = peer::build(&config()).await.unwrap();
        let init = RTCRtpTransceiverInit {
            direction: RTCRtpTransceiverDirection::Recvonly,
            ..Default::default()
        };
        built
            .connection
            .add_transceiver_from_kind(RtpCodecKind::Video, Some(init))
            .await
            .unwrap();
        let offer = peer::local(&built, false, &config()).await.unwrap();
        (Self { built, track: None }, offer)
    }

    async fn answer(&self, answer: String) {
        let description = RTCSessionDescription::answer(answer).unwrap();
        self.built.connection.set_remote_description(description).await.unwrap();
    }

    /// Wait for a packet marked `tag`.
    async fn sees(&mut self, tag: u8) {
        timeout(DEADLINE, async {
            loop {
                if self.track.is_none() {
                    self.track = self.built.tracks.recv().await;
                }
                let track = self.track.clone().unwrap();
                if let Some(TrackRemoteEvent::OnRtpPacket(packet)) = track.poll().await
                    && packet.payload.first() == Some(&tag)
                {
                    return;
                }
            }
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn two_pages_get_the_camera_and_keep_it_across_a_renewal() {
    let fanout = Fanout::default();
    let lines = [
        Line {
            media: Media::Video,
            receive: true,
        },
        Line {
            media: Media::Audio,
            receive: false,
        },
    ];
    let (first, offer) = Upstream::offer(&config(), &lines).await.unwrap();
    assert!(offer.find("m=video").unwrap() < offer.find("m=audio").unwrap());
    let (_ring, answer, _sends) = camera(&offer, b'A').await;
    first.attach(&answer, fanout.feed()).await.unwrap();

    let mut pages = Vec::new();
    for _ in 0..2 {
        let (mut page, offer) = Page::offer().await;
        let before = fanout.keyframe_requests();
        let (subscriber, answer) = fanout.subscribe(&offer, &config()).await.unwrap();
        assert!(fanout.keyframe_requests() > before, "a join asks for a keyframe");
        page.answer(answer).await;
        page.sees(b'A').await;
        pages.push((page, subscriber));
    }

    // Renewal: a second session takes over; the pages keep their peers.
    let (second, offer) = Upstream::offer(&config(), &lines).await.unwrap();
    let (ring, answer, _sends) = camera(&offer, b'B').await;
    second.attach(&answer, fanout.feed()).await.unwrap();
    for (page, _) in &mut pages {
        page.sees(b'B').await;
    }
    drop(first);

    // The camera hangs up (another viewer preempted it): the upstream ends.
    let mut ended = second.ended();
    assert!(!*ended.borrow());
    let _ = ring.close().await;
    // Nothing is in flight any more: the upstream notices once its ICE
    // disconnected timeout elapses on the paused clock, not five real seconds.
    tokio::time::pause();
    timeout(DEADLINE, ended.wait_for(|ended| *ended))
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn the_fan_out_goes_silent_once_no_packet_came_for_the_silence() {
    let fanout = Fanout::default();
    let feed = fanout.feed();
    let start = tokio::time::Instant::now();
    let quiet = fanout.clone();
    let silent = tokio::spawn(async move {
        quiet.silent(Duration::from_secs(10)).await;
        tokio::time::Instant::now()
    });
    for seq in 1..=5u16 {
        tokio::time::sleep(Duration::from_secs(5)).await;
        feed.push(packet(seq, u32::from(seq) * 3000));
    }
    assert_eq!(silent.await.unwrap() - start, Duration::from_secs(35));
}
