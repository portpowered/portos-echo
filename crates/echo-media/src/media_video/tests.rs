//! The queue's bound, the coalesced keyframe request, packet times and answers.
use super::{
    AccessUnit, Lane, MAX_ACCESS_UNIT, VideoChannel, VideoSent, VideoState, VideoUplink, packets::Packets, read_answer,
};
use crate::{Error, MediaPeer, Peer, PeerState};
use rtc::rtp::Packet;
use std::{num::NonZeroUsize, sync::Arc, time::Duration};
use webrtc::peer_connection::RTCSessionDescription;

fn unit(millis: u64, keyframe: bool) -> AccessUnit {
    let nal = if keyframe { 0x65 } else { 0x41 };
    AccessUnit {
        data: vec![0, 0, 0, 1, nal, 1, 2, 3],
        captured: Duration::from_millis(millis),
        keyframe,
    }
}

/// A connected peer whose answer took the video, with room for two units and
/// nothing that sends them.
fn connected() -> (Peer, Arc<dyn VideoChannel>) {
    let peer = Peer::controlled_with(Some(VideoUplink {
        queue_units: NonZeroUsize::new(2).unwrap(),
    }));
    let video = peer.video().unwrap();
    (peer, video)
}

const QUEUED: VideoSent = VideoSent {
    queued: true,
    dropped: 0,
};

fn refused(dropped: usize) -> VideoSent {
    VideoSent { queued: false, dropped }
}

#[tokio::test]
async fn a_full_queue_drops_to_the_next_keyframe_and_reports_it_once() {
    let (peer, video) = connected();
    let lane = peer.shared.video.clone().unwrap();
    assert_eq!(video.send_unit(unit(0, true)), Err(Error::NotConnected));
    peer.shared.state.send_replace(PeerState::Connected);
    assert_eq!(video.send_unit(unit(0, true)), Err(Error::State), "no answer yet");
    lane.answered(Some(102));
    assert_eq!(video.state(), VideoState::Accepted);

    let send = |millis, keyframe| video.send_unit(unit(millis, keyframe)).unwrap();
    assert_eq!(send(0, false), refused(0), "a stream starts with a keyframe");
    assert_eq!(send(1, true), QUEUED);
    assert_eq!(send(2, false), QUEUED);
    assert_eq!(send(3, false), refused(3));
    assert_eq!(send(4, false), refused(0));
    assert_eq!(send(5, true), QUEUED);
    assert_eq!(send(6, false), QUEUED);
    // A keyframe that finds the queue full goes instead of what waited.
    assert_eq!(
        send(7, true),
        VideoSent {
            queued: true,
            dropped: 2
        }
    );
    assert_eq!(send(8, false), QUEUED);
    let huge = AccessUnit {
        data: vec![0; MAX_ACCESS_UNIT + 1],
        ..unit(9, true)
    };
    assert_eq!(video.send_unit(huge), Ok(refused(3)));

    assert_eq!(video.send_unit(unit(10, true)), Ok(QUEUED));
    video.stop();
    assert_eq!(video.send_unit(unit(11, false)), Ok(refused(0)));
    assert_eq!(video.send_unit(unit(12, true)), Ok(QUEUED));
    let next = lane.queue.pop().await.unwrap();
    assert_eq!(next.captured, Duration::from_millis(12), "nothing from before the stop");
}

#[tokio::test]
async fn keyframe_requests_nobody_waited_for_are_one_and_the_peers_end_ends_the_wait() {
    let (mut peer, video) = connected();
    let lane = peer.shared.video.clone().unwrap();
    for _ in 0..3 {
        lane.request_keyframe();
    }
    assert!(video.keyframe_wanted().await);
    let mut wait = video.keyframe_wanted();
    assert!(tokio::time::timeout(Duration::ZERO, &mut wait).await.is_err());
    peer.close().await.unwrap();
    assert!(!wait.await);
    assert!(!video.keyframe_wanted().await);
    assert_eq!(video.send_unit(unit(0, true)), Err(Error::Closed));
}

#[test]
fn timestamps_follow_the_capture_clock_over_gaps_wraps_and_restarts() {
    let mut packets = Packets::new(7);
    let mut stamp = |micros| {
        let unit = AccessUnit {
            captured: Duration::from_micros(micros),
            ..unit(0, true)
        };
        packets.of(unit, 102)[0].header.timestamp
    };
    let start = 1_000_000_000;
    let first = stamp(start);
    // Counted from the start, so the rounding of each frame never adds up.
    assert_eq!(stamp(start + 33_333).wrapping_sub(first), 3_000);
    assert_eq!(stamp(start + 333_333).wrapping_sub(first), 30_000);
    // Ten minutes with the shutter closed, then fourteen hours: past the 32-bit wrap.
    assert_eq!(stamp(start + 600_000_000).wrapping_sub(first), 54_000_000);
    let late = stamp(start + 50_400_000_000);
    assert_eq!(late.wrapping_sub(first), 241_032_704);
    // The camera's clock starts again.
    assert_eq!(stamp(5).wrapping_sub(late), 3_000);
    assert_eq!(stamp(1_000_005).wrapping_sub(late), 93_000);
}

#[test]
fn only_a_units_last_packet_is_marked_and_a_unit_without_a_picture_sends_none() {
    let mut packets = Packets::new(7);
    let mut big = unit(0, true);
    big.data.resize(3_000, 9);
    let sent = packets.of(big, 102);
    let marks: Vec<_> = sent.iter().map(|p| p.header.marker).collect();
    assert_eq!(marks, [false, false, true]);
    let sequence = |p: &Packet| p.header.sequence_number;
    assert_eq!(sequence(&sent[2]).wrapping_sub(sequence(&sent[0])), 2);
    let parameters = AccessUnit {
        data: vec![0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 1],
        ..unit(1, true)
    };
    assert_eq!(packets.of(parameters, 102).len(), 0);
}

fn read(video: &str) -> (Option<u8>, String) {
    let head = "v=0\r\no=- 1 1 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:0\r\n"; // lint-rules: allow-literal inert SDP fixture, never dialed
    let answer = RTCSessionDescription::answer(format!("{head}{video}")).unwrap();
    let (payload, answer) = read_answer(answer).unwrap();
    (payload, answer.sdp)
}

#[test]
fn the_answer_takes_or_rejects_the_video() {
    let taken = "m=video 9 UDP/TLS/RTP/SAVPF 96 102\r\na=mid:camera\r\na=rtpmap:102 H264/90000\r\n"; // lint-rules: allow-literal SDP, no host
    assert_eq!(read(taken).0, Some(102));
    assert_eq!(read(&format!("{taken}a=recvonly\r\n")).0, Some(102));
    assert_eq!(read(&format!("{taken}a=inactive\r\n")).0, None);
    assert_eq!(read(&taken.replace("H264", "H265")).0, None);
    assert_eq!(read("").0, None);
    // Rejected, naming a codec it does not describe, and without its mid.
    let (payload, answer) = read("m=video 0 UDP/TLS/RTP/SAVPF 102\r\n");
    assert_eq!(payload, None);
    let rejected = "m=video 0 UDP/TLS/RTP/SAVPF 0\r\na=mid:1\r\na=inactive\r\n"; // lint-rules: allow-literal SDP, no host
    assert!(answer.ends_with(rejected));
}

#[test]
fn the_queue_size_is_checked() {
    for (units, valid) in [(1, true), (64, true), (65, false)] {
        let config = crate::PeerConfig {
            video: Some(VideoUplink {
                queue_units: NonZeroUsize::new(units).unwrap(),
            }),
            ..crate::PeerConfig::default()
        };
        assert_eq!(crate::media_signal::validate(&config).is_ok(), valid);
    }
    assert_eq!(Lane::new(VideoUplink::default()).state(), VideoState::Offered);
}
