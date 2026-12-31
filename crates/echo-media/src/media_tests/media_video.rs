//! The camera uplink between in-process peers over loopback. The far side is a
//! general webrtc-rs peer, as a server is; waits are deadlines, never sleeps.
use crate::{
    AccessUnit, MediaPeer, Peer, PeerConfig, PeerState, VideoChannel, VideoSent, VideoState, VideoUplink,
    rtp_fanout::peer,
};
use rtc::{
    rtcp::{
        Packet as Rtcp,
        payload_feedbacks::{
            full_intra_request::{FirEntry, FullIntraRequest},
            picture_loss_indication::PictureLossIndication,
        },
    },
    rtp::{codec::h264::H264Packet, packetizer::Depacketizer},
};
use std::{sync::Arc, time::Duration};
use tokio::time::timeout;
use webrtc::{
    media_stream::track_remote::{TrackRemote, TrackRemoteEvent},
    peer_connection::RTCSessionDescription,
};

const DEADLINE: Duration = Duration::from_secs(10);

/// The audio-only offer as it was before the uplink existed, taken from that code.
const AUDIO: &str = "m=audio 9 UDP/TLS/RTP/SAVPF 111
c=IN IP4 0.0.0.0
a=setup:actpass
a=mid:0
a=ice-ufrag:
a=ice-pwd:
a=rtcp-mux
a=rtcp-rsize
a=rtpmap:111 opus/48000/2
a=fmtp:111 minptime=10;useinbandfec=1
a=msid:
a=ssrc:
a=ssrc:
a=ssrc:
a=ssrc:
a=sendrecv
a=end-of-candidates
";
const VIDEO: &str = "m=video 9 UDP/TLS/RTP/SAVPF 102
c=IN IP4 0.0.0.0
a=setup:actpass
a=mid:1
a=ice-ufrag:
a=ice-pwd:
a=rtcp-mux
a=rtcp-rsize
a=rtpmap:102 H264/90000
a=fmtp:102 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f
a=rtcp-fb:102 nack
a=rtcp-fb:102 nack pli
a=rtcp-fb:102 ccm fir
a=msid:
a=ssrc:
a=ssrc:
a=ssrc:
a=ssrc:
a=sendonly
";

fn expected(bundle: &str, media: &str, events_mid: u8) -> String {
    format!(
        "v=0\no=\ns=-\nt=0 0\na=fingerprint:\na=extmap-allow-mixed\na=group:BUNDLE {bundle}\n{media}\
         m=application 9 UDP/DTLS/SCTP webrtc-datachannel\nc=IN IP4 0.0.0.0\na=setup:actpass\na=mid:{events_mid}\n\
         a=sendrecv\na=sctp-port:5000\na=max-message-size:65536\na=ice-ufrag:\na=ice-pwd:\n"
    )
}

/// The offer without its candidates and the values of its random fields.
fn masked(offer: &str) -> String {
    let random = [
        "o=",
        "a=fingerprint:",
        "a=ice-ufrag:",
        "a=ice-pwd:",
        "a=ssrc:",
        "a=msid:",
    ];
    let fixed = offer.lines().filter(|line| !line.starts_with("a=candidate:"));
    fixed.fold(String::new(), |text, line| {
        let field = random.iter().find(|field| line.starts_with(**field));
        text + field.unwrap_or(&line) + "\n"
    })
}

fn config() -> PeerConfig {
    PeerConfig {
        video: Some(VideoUplink::default()),
        ..super::config()
    }
}

#[tokio::test]
async fn only_a_configured_uplink_changes_the_offer() {
    let video = format!("{AUDIO}{VIDEO}");
    for (config, expected) in [
        (super::config(), expected("0 1", AUDIO, 1)),
        (config(), expected("0 1 2", &video, 2)),
    ] {
        let mut peer = Peer::create(config).await.unwrap();
        assert_eq!(peer.video().is_some(), expected.contains("m=video"));
        assert_eq!(masked(&peer.offer().await.unwrap()), expected);
        peer.close().await.unwrap();
    }
}

async fn connected(peer: &Peer) {
    let mut states = peer.states();
    let state = states.wait_for(|state| *state != PeerState::Connecting);
    assert_eq!(*timeout(DEADLINE, state).await.unwrap().unwrap(), PeerState::Connected);
}

#[tokio::test]
async fn a_call_whose_answer_rejects_the_video_keeps_its_audio() {
    let mut a = Peer::create(config()).await.unwrap();
    // It knows Opus only.
    let mut b = Peer::build(super::config(), true).await.unwrap();
    let offer = a.offer().await.unwrap();
    b.begin().unwrap();
    b.remote(&offer, false).await.unwrap();
    let answer = b.local(true).await.unwrap();
    assert!(answer.contains("m=video 0 "));
    let video = a.video().unwrap();
    assert_eq!(video.state(), VideoState::Offered);
    // As other stacks reject: the payload type stays, with nothing to describe it.
    let answer = answer.replace("m=video 0 UDP/TLS/RTP/SAVPF 0", "m=video 0 UDP/TLS/RTP/SAVPF 102");
    a.apply_answer(&answer).await.unwrap();
    connected(&a).await;
    connected(&b).await;
    assert_eq!(video.state(), VideoState::Rejected);
    assert_eq!(video.send_unit(unit(0, 10)), Err(crate::Error::State));
    for _ in 0..10 {
        a.send([1000; 320]).unwrap();
    }
    assert!(timeout(DEADLINE, b.recv()).await.unwrap().unwrap().is_some());
    a.close().await.unwrap();
    b.close().await.unwrap();
}

/// A keyframe with its parameter sets and a picture of `size` bytes.
fn unit(millis: u64, size: usize) -> AccessUnit {
    let mut data = vec![0, 0, 0, 1, 0x67, 66, 224, 31, 0, 0, 0, 1, 0x68, 206, 60, 128];
    data.extend([0, 0, 0, 1, 0x65]);
    data.resize(data.len() + size, 7);
    AccessUnit {
        data,
        captured: Duration::from_millis(millis),
        keyframe: true,
    }
}

/// The next whole unit the far side gets, and its RTP timestamp.
async fn received(track: &Arc<dyn TrackRemote>) -> (Vec<u8>, u32) {
    let mut depacketizer = H264Packet::default();
    let mut data = Vec::new();
    loop {
        let event = timeout(DEADLINE, track.poll()).await.unwrap().unwrap();
        if let TrackRemoteEvent::OnRtpPacket(packet) = event {
            data.extend(depacketizer.depacketize(&packet.payload).unwrap());
            if packet.header.marker {
                return (data, packet.header.timestamp);
            }
        }
    }
}

/// A call whose far side takes the video.
async fn call() -> (Peer, Arc<dyn VideoChannel>, peer::Built) {
    let near = Peer::create(config()).await.unwrap();
    let far = peer::build(&super::config()).await.unwrap();
    let offer = RTCSessionDescription::offer(near.offer().await.unwrap()).unwrap();
    far.connection.set_remote_description(offer).await.unwrap();
    let answer = peer::local(&far, true, &super::config()).await.unwrap();
    near.apply_answer(&answer).await.unwrap();
    connected(&near).await;
    let video = near.video().unwrap();
    assert_eq!(video.state(), VideoState::Accepted);
    (near, video, far)
}

#[tokio::test]
async fn units_arrive_whole_and_on_time_and_keyframe_requests_come_back() {
    let (mut near, video, mut far) = call().await;
    // More packets than the send path may hold at once, then a gap of a minute.
    let sent = [unit(40, 60_000), unit(80, 10), unit(60_080, 3_000)];
    let mut track = None;
    let mut stamps = Vec::new();
    for unit in sent {
        let queued = VideoSent {
            queued: true,
            dropped: 0,
        };
        assert_eq!(video.send_unit(unit.clone()), Ok(queued));
        if track.is_none() {
            track = timeout(DEADLINE, far.tracks.recv()).await.unwrap();
        }
        let (data, stamp) = received(track.as_ref().unwrap()).await;
        assert!(data == unit.data, "{} of {} bytes", data.len(), unit.data.len());
        stamps.push(stamp);
    }
    assert_eq!(stamps[1].wrapping_sub(stamps[0]), 3_600);
    assert_eq!(stamps[2].wrapping_sub(stamps[1]), 5_400_000);

    let track = track.unwrap();
    let media_ssrc = track.ssrcs().await[0];
    let pli = PictureLossIndication {
        sender_ssrc: 0,
        media_ssrc,
    };
    let fir = FullIntraRequest {
        sender_ssrc: 0,
        media_ssrc: 0,
        fir: vec![FirEntry {
            ssrc: media_ssrc,
            sequence_number: 1,
        }],
    };
    let requests: [Box<dyn Rtcp>; 2] = [Box::new(pli), Box::new(fir)];
    for request in requests {
        track.write_rtcp(vec![request]).await.unwrap();
        assert!(timeout(DEADLINE, video.keyframe_wanted()).await.unwrap());
    }
    near.close().await.unwrap();
    let _ = far.connection.close().await;
}
