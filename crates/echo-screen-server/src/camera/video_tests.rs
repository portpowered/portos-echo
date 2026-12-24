use super::*;
use crate::camera::{Connection, LEGACY_STILL_BUDGET};

const ID: &str = "0123456789abcdef0123456789abcdef";
const KEY: [u8; 6] = [0, 0, 0, 1, 0x67, 0x42];
const DELTA: [u8; 6] = [0, 0, 0, 1, 0x41, 0x9a];
const REQUEST: StreamRequest = StreamRequest {
    interval: Duration::from_secs(1),
    max_bytes: 49_152,
    max_duration: Duration::from_mins(30),
    look: false,
    look_hz: None,
    frames: true,
};

fn vectors(name: &str) -> Vec<Vec<&'static str>> {
    include_str!("../../../../tests/echo-screen/camera-vectors.tsv")
        .lines()
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .filter(|line| line[2] == name || line.get(3) == Some(&name))
        .collect()
}

fn unit(flags: u8, micros: u64, data: &[u8]) -> Vec<u8> {
    let length = u32::try_from(data.len()).unwrap().to_be_bytes();
    [&length[..], &[flags], &micros.to_be_bytes(), data].concat()
}

fn attached(video: bool) -> (Camera, Connection, mpsc::Receiver<Event>) {
    let camera = Camera::default();
    let (connection, events) = camera.attach(ID.into(), LEGACY_STILL_BUDGET).unwrap();
    if video {
        camera.offer_video(ID);
    }
    (camera, connection, events)
}

fn started(camera: &Camera) -> (FrameStream, VideoStream) {
    camera.stream_with_video("0", REQUEST, 30, 1_000).unwrap()
}

/// Post units by number; `true` marks a keyframe.
fn post(camera: &Camera, units: &[(u64, bool)]) -> StatusCode {
    let units = units.iter().map(|(seq, keyframe)| VideoUnit {
        seq: *seq,
        data: KEY.to_vec(),
        keyframe: *keyframe,
        captured_at: SystemTime::UNIX_EPOCH,
    });
    let mut lock = camera.session.lock().unwrap();
    accept(lock.as_mut().unwrap(), units.collect()).unwrap_or_else(|status| status)
}

fn taken(video: &mut VideoStream) -> Vec<u64> {
    std::iter::from_fn(|| video.units.try_recv().ok())
        .map(|unit| unit.seq)
        .collect()
}

#[test]
fn video_events_match_the_shared_vectors_and_need_an_app_with_the_mode() {
    let (camera, _connection, mut events) = attached(false);
    let refused = camera.stream_with_video("0", REQUEST, 30, 1_000).err();
    assert_eq!(refused, Some(CaptureError::Unavailable));
    assert!(events.try_recv().is_err(), "an older app is never sent the new fields");

    let (camera, _connection, mut events) = attached(true);
    for (fps, kbps) in [(0, 1_000), (31, 1_000), (30, 99), (30, 4_001)] {
        let refused = camera.stream_with_video("0", REQUEST, fps, kbps).err();
        assert_eq!(refused, Some(CaptureError::Camera));
    }
    let (stream, video) = started(&camera);
    assert!(video.control.rate(15) && video.control.keyframe() && !video.control.rate(31));
    let id = video.control.id.clone();
    let started = vectors("stream").pop().unwrap();
    let asked = vectors("stream_video");
    for vector in [&started, &asked[0], &asked[1]] {
        let (name, data) = wire::named(Some(events.try_recv().unwrap())).unwrap();
        assert_eq!((name, data.replace(&id, ID).as_str()), (vector[3], vector[4]));
    }
    drop(stream);
    assert!(matches!(events.try_recv(), Ok(Event::StreamStop(_))));
    assert!(!video.control.keyframe(), "a stopped stream takes no request");
}

#[test]
fn a_batch_needs_its_proof_and_whole_bounded_annex_b_units() {
    let key: [u8; 32] = Sha256::digest(b"synthetic-screen-pair").into();
    let vector = &vectors("video")[0];
    let mut proof = [0_u8; 32];
    hex::decode_to_slice(vector[0], &mut proof).unwrap();
    let body = [unit(1, 1_000_000, &KEY), unit(0, 1_033_333, &DELTA)].concat();
    let mut headers = HeaderMap::new();
    headers.insert("content-type", vector[5].parse().unwrap());
    headers.insert(crate::camera::stream::SEQ, vector[4].parse().unwrap());
    assert!(is_batch(&headers));
    let units = verified(&key, ID, &proof, ID, &headers, &body).unwrap();
    let read: Vec<_> = units
        .iter()
        .map(|unit| (unit.seq, unit.keyframe, unit.data.as_slice(), unit.captured_at))
        .collect();
    let at = |micros| SystemTime::UNIX_EPOCH + Duration::from_micros(micros);
    assert_eq!(
        read,
        [
            (9, true, KEY.as_slice(), at(1_000_000)),
            (10, false, DELTA.as_slice(), at(1_033_333)),
        ]
    );
    let changed = body.iter().rev().copied().collect::<Vec<_>>();
    assert_eq!(
        verified(&key, ID, &proof, ID, &headers, &changed),
        Err(StatusCode::UNAUTHORIZED)
    );

    let largest = [&KEY[..], &vec![1; MAX_UNIT_BYTES - KEY.len()]].concat();
    assert_eq!(parse(1, &unit(1, 0, &largest)).unwrap().len(), 1);
    assert_eq!(parse(1, &unit(0, 0, &DELTA).repeat(32)).unwrap().len(), 32);
    for refused in [
        Vec::new(),
        body[..body.len() - 1].to_vec(),
        [&body[..], &[0]].concat(),
        unit(2, 0, &KEY),
        unit(1, 0, &[]),
        unit(1, 0, &KEY[4..]),
        unit(1, 0, &[&largest[..], &[1]].concat()),
        unit(0, 0, &DELTA).repeat(33),
    ] {
        assert_eq!(parse(1, &refused), None);
    }
}

#[test]
fn a_lost_unit_holds_everything_until_a_keyframe_and_asks_for_one_once() {
    let (camera, _connection, mut events) = attached(true);
    let (stream, mut video) = started(&camera);
    events.try_recv().unwrap();
    assert_eq!(post(&camera, &[(1, true), (2, false)]), StatusCode::NO_CONTENT);
    assert_eq!(post(&camera, &[(2, false)]), StatusCode::CONFLICT, "a repeated batch");
    // Unit 3 is lost: 4 and 5 cannot be decoded, 6 can.
    assert_eq!(post(&camera, &[(4, false)]), StatusCode::NO_CONTENT);
    assert_eq!(post(&camera, &[(5, false)]), StatusCode::NO_CONTENT);
    assert!(matches!(events.try_recv(), Ok(Event::Video { fps: None, .. })));
    assert!(events.try_recv().is_err(), "one request for one gap");
    assert_eq!(post(&camera, &[(6, true), (7, false)]), StatusCode::NO_CONTENT);
    assert_eq!(taken(&mut video), [1, 2, 6, 7]);

    drop(stream);
    assert_eq!(post(&camera, &[(8, false)]), StatusCode::CONFLICT);
    assert!(video.units.is_closed());
}

/// The bridge holds one second; what a stalled reader misses ends at a keyframe.
#[test]
fn a_stalled_reader_loses_the_newest_units_and_costs_one_request() {
    let (camera, _connection, mut events) = attached(true);
    let (_stream, mut video) = started(&camera);
    events.try_recv().unwrap();
    let burst: Vec<_> = (1..=38).map(|seq| (seq, seq == 1 || seq == 33)).collect();
    assert_eq!(post(&camera, &burst), StatusCode::NO_CONTENT);
    assert!(matches!(events.try_recv(), Ok(Event::Video { fps: None, .. })));
    assert_eq!(post(&camera, &[(39, true)]), StatusCode::NO_CONTENT);
    assert!(events.try_recv().is_err(), "a stalled reader costs one request");
    assert_eq!(taken(&mut video), (1..=30).collect::<Vec<_>>());
    assert_eq!(post(&camera, &[(40, false), (41, true)]), StatusCode::NO_CONTENT);
    assert_eq!(taken(&mut video), [41]);
}

#[test]
fn a_refusal_names_a_fixed_word_and_an_attach_offers_the_mode() {
    assert_eq!(refusal(br#"{"video":"no_encoder"}"#), Some("no_encoder"));
    assert_eq!(refusal(br#"{"video":"session"}"#), Some("session"));
    assert_eq!(refusal(br#"{"video":"encoder"}"#), Some("encoder"));
    for other in [
        &br#"{"error":"busy"}"#[..],
        br#"{"video":"x"}"#,
        br#"{"video":"session","a":1}"#,
    ] {
        assert_eq!(refusal(other), None);
    }
    let mut headers = HeaderMap::new();
    assert!(!offered(&headers));
    headers.insert(VIDEO, "h264".parse().unwrap());
    assert!(offered(&headers));
}
