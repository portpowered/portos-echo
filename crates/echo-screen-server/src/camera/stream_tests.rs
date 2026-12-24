use super::*;
use axum::response::{IntoResponse, Sse};
use std::convert::Infallible;

const ID: &str = "0123456789abcdef0123456789abcdef";
const VECTOR_DATA: &str = include_str!("../../../../tests/echo-screen/camera-vectors.tsv");

fn vectors(name: &str) -> Vec<&'static str> {
    VECTOR_DATA
        .lines()
        .find(|line| line.split('\t').nth(3) == Some(name) || line.split('\t').nth(2) == Some(name))
        .unwrap()
        .split('\t')
        .collect()
}

fn request(interval_ms: u64) -> StreamRequest {
    StreamRequest {
        interval: Duration::from_millis(interval_ms),
        max_bytes: 49_152,
        max_duration: Duration::from_mins(30),
        look: false,
        look_hz: None,
        frames: true,
    }
}

/// The stream event's fields: id, camera, interval, byte budget and duration.
fn opened(event: Option<Event>) -> Option<(String, String, u64, usize, u64)> {
    match event? {
        Event::Stream {
            id,
            camera_id,
            interval_ms,
            max_bytes,
            max_ms,
            ..
        } => Some((id, camera_id, interval_ms, max_bytes, max_ms)),
        _ => None,
    }
}

#[tokio::test]
async fn stream_events_and_frames_match_the_shared_vectors() {
    let key: [u8; 32] = Sha256::digest(b"synthetic-screen-pair").into();
    assert_signed_stream(&key, &vectors("stream"), false).await;
    let look_only = VECTOR_DATA.lines().find(|line| line.contains("lookHz")).unwrap();
    let look_only = look_only.split('\t').collect::<Vec<_>>();
    assert_signed_stream(&key, &look_only, true).await;
    let stop = wire::named(Some(Event::StreamStop(ID.into()))).unwrap();
    assert_eq!(stop, ("stream_stop", vectors("stream_stop")[4].to_owned()));

    let line = vectors("frame");
    let mut proof = [0_u8; 32];
    hex::decode_to_slice(line[0], &mut proof).unwrap();
    let mut headers = HeaderMap::new();
    for (name, value) in [
        ("content-type", line[5]),
        (SEQ, line[4]),
        (WIDTH, line[6]),
        (HEIGHT, line[7]),
        (SAMPLED_AT, line[8]),
    ] {
        headers.insert(name, value.parse().unwrap());
    }
    let jpeg = [0xFF_u8, 0xD8, 0xFF, 0xD9];
    let metadata = Metadata::read(&headers).unwrap();
    assert!(metadata.verify(&key, ID, &proof, ID, &jpeg));
    assert!(!metadata.verify(&key, ID, &proof, "f123456789abcdef0123456789abcdef", &jpeg));
    let frame = metadata.result(jpeg.to_vec()).unwrap().unwrap();
    assert_eq!(
        (frame.seq, frame.width, frame.height, frame.jpeg.len()),
        (7, 640, 480, 4)
    );
    headers.insert(SEQ, "8".parse().unwrap());
    assert!(!Metadata::read(&headers).unwrap().verify(&key, ID, &proof, ID, &jpeg));
}

async fn assert_signed_stream(key: &[u8; 32], vector: &[&str], look_only: bool) {
    let event = Event::Stream {
        id: ID.into(),
        camera_id: "0".into(),
        interval_ms: 1_000,
        max_bytes: 49_152,
        max_ms: 1_800_000,
        look: look_only,
        look_hz: look_only.then_some(2),
        frames: !look_only,
        video: None,
    };
    let frame = wire::frame(key, ID, Some(event)).unwrap();
    let response = Sse::new(futures_util::stream::iter([Ok::<_, Infallible>(frame)])).into_response();
    let body = to_bytes(response.into_body(), 512).await.unwrap();
    let expected = format!("event: {}\nid: {}\ndata: {}\n\n", vector[3], vector[0], vector[4]);
    assert_eq!(body.as_ref(), expected.as_bytes());
}

#[tokio::test]
async fn stream_accepts_look_rate_bounds_and_refuses_outside_them_before_sending() {
    let camera = Camera::default();
    let (_connection, mut events) = camera.attach(ID.into(), crate::camera::LEGACY_STILL_BUDGET).unwrap();
    let look_only = StreamRequest {
        look: true,
        frames: false,
        ..request(1_000)
    };
    for rate in [0, 11] {
        let request = StreamRequest {
            look_hz: Some(rate),
            ..look_only
        };
        assert_eq!(camera.stream("0", request).err(), Some(CaptureError::Camera));
        assert!(matches!(
            events.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
    }
    for rate in [1, 10] {
        let request = StreamRequest {
            look_hz: Some(rate),
            ..look_only
        };
        let stream = camera.stream("0", request).unwrap();
        let start = events.try_recv();
        drop(stream);
        let stop = events.try_recv();
        assert!(
            matches!(
                (start, stop),
                (
                    Ok(Event::Stream {
                        id,
                        look: true,
                        look_hz: Some(look_hz),
                        frames: false,
                        ..
                    }),
                    Ok(Event::StreamStop(stopped)),
                ) if look_hz == rate && stopped == id
            ),
            "expected a look-only start and matching stop at {rate} Hz"
        );
    }
}

#[test]
fn stream_end_report_matches_the_vector_and_carries_no_image_fields() {
    let key: [u8; 32] = Sha256::digest(b"synthetic-screen-pair").into();
    let line = include_str!("../../../../tests/echo-screen/camera-vectors.tsv")
        .lines()
        .find(|line| line.contains("\tframe\t") && line.contains("application/json"))
        .unwrap()
        .split('\t')
        .collect::<Vec<_>>();
    let mut proof = [0_u8; 32];
    hex::decode_to_slice(line[0], &mut proof).unwrap();
    let mut headers = HeaderMap::new();
    headers.insert("content-type", "application/json".parse().unwrap());
    headers.insert(SEQ, line[4].parse().unwrap());
    let body = br#"{"error":"camera_error"}"#;
    let metadata = Metadata::read(&headers).unwrap();
    assert!(metadata.verify(&key, ID, &proof, ID, body));
    assert_eq!(metadata.result(body.to_vec()), Some(Err((8, CaptureError::Camera))));
    headers.insert(WIDTH, "640".parse().unwrap());
    assert_eq!(Metadata::read(&headers).err(), Some(StatusCode::BAD_REQUEST));
}

#[tokio::test]
async fn stream_needs_an_app_bounds_and_one_owner_and_stops_on_drop() {
    let camera = Camera::default();
    assert_eq!(
        camera.stream("0", request(1_000)).err(),
        Some(CaptureError::Unavailable)
    );
    let (_connection, mut events) = camera.attach(ID.into(), crate::camera::LEGACY_STILL_BUDGET).unwrap();
    for refused in [request(99), request(60_001)] {
        assert_eq!(camera.stream("0", refused).err(), Some(CaptureError::Camera));
    }
    let small = StreamRequest {
        max_bytes: 4_095,
        ..request(1_000)
    };
    assert_eq!(camera.stream("0", small).err(), Some(CaptureError::Camera));
    let stream = camera.stream("0", request(1_000)).unwrap();
    let (id, camera_id, interval_ms, max_bytes, max_ms) = opened(events.recv().await).unwrap();
    assert_eq!(
        (camera_id.as_str(), interval_ms, max_bytes, max_ms),
        ("0", 1_000, 49_152, 1_800_000)
    );
    assert!(wire::opaque_id(&id));
    assert_eq!(camera.stream("0", request(1_000)).err(), Some(CaptureError::Busy));
    drop(stream);
    assert!(matches!(events.recv().await, Some(Event::StreamStop(stopped)) if stopped == id));
    let again = camera.stream("0", request(3_000)).unwrap();
    assert!(matches!(
        events.recv().await,
        Some(Event::Stream { interval_ms: 3_000, .. })
    ));
    drop(again);
}

#[tokio::test]
async fn stream_keeps_the_newest_frame_requires_rising_seq_and_ends_on_report() {
    let camera = Camera::default();
    let (_connection, mut events) = camera.attach(ID.into(), crate::camera::LEGACY_STILL_BUDGET).unwrap();
    let mut stream = camera.stream("0", request(1_000)).unwrap();
    let counted = stream.counted_frames();
    assert_eq!(*counted.borrow(), (0, None));
    let id = opened(events.recv().await).unwrap().0;
    let frame = |seq| {
        Ok(StreamFrame {
            seq,
            jpeg: vec![0xFF, 0xD8, 0xFF, 0xD9],
            width: 640,
            height: 480,
            sampled_at: SystemTime::UNIX_EPOCH,
        })
    };
    let take = |result| camera.with_stream(ID, &id, |session| accept(session, result));
    assert_eq!(take(frame(1)), Some(Ok(StatusCode::NO_CONTENT)));
    assert_eq!(take(frame(3)), Some(Ok(StatusCode::NO_CONTENT)));
    assert_eq!(take(frame(3)), Some(Err(StatusCode::CONFLICT)));
    assert_eq!(take(frame(2)), Some(Err(StatusCode::CONFLICT)));
    {
        let latest = stream.frames.borrow_and_update();
        assert_eq!(latest.as_ref().map(|frame| frame.seq), Some(3));
        let update = counted.borrow();
        assert_eq!(update.0, 2);
        assert!(Arc::ptr_eq(latest.as_ref().unwrap(), update.1.as_ref().unwrap()));
    }
    assert_eq!(
        camera.with_stream("f123456789abcdef0123456789abcdef", &id, |_| ()),
        None
    );
    assert_eq!(take(Err((4, CaptureError::Camera))), Some(Ok(StatusCode::NO_CONTENT)));
    assert_eq!(*stream.ended.borrow(), Some(CaptureError::Camera));
    assert_eq!(counted.borrow().0, 2);
    assert!(counted.has_changed().is_err());
    assert_eq!(take(frame(5)), None, "an ended stream takes no frames");
    drop(stream);
    assert!(events.try_recv().is_err(), "an ended stream sends no stop");
    let next = camera.stream("0", request(1_000)).unwrap();
    assert_eq!(*next.counted_frames().borrow(), (0, None));
}
