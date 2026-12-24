use super::{
    CaptureError, Event, Sample,
    report::{CAPTURE, CaptureReport},
};
use axum::{
    body::Bytes,
    http::{HeaderMap, StatusCode},
    response::sse::Event as Frame,
};
use hmac::{Hmac, KeyInit as _, Mac as _};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use std::time::{Duration, SystemTime};
use tokio::time::Instant;

pub(super) const NONCE: &str = "x-echo-camera-nonce";
pub(super) const PROOF: &str = "x-echo-camera-proof";
/// The most `remainingMs` the attaching app accepts. Unsigned on purpose: an
/// older bridge ignores it and still verifies the attach proof, and the bridge
/// caps it at `STILL_BUDGET_MAX`, so a changed value only moves a time budget
/// within that cap.
const STILL_MAX: &str = "x-echo-camera-still-max-ms";
const WIDTH: &str = "x-echo-camera-width";
const HEIGHT: &str = "x-echo-camera-height";
const SAMPLED_AT: &str = "x-echo-camera-sampled-at-ms";
const DOMAIN: &str = "echo-screen-camera/v1";

pub(super) fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let all = headers.get_all(name);
    let mut values = all.iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

pub(super) fn opaque_id(text: &str) -> bool {
    lower_hex(text, 32)
}

fn lower_hex(text: &str, size: usize) -> bool {
    text.len() == size
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn mac(key: &[u8; 32], direction: &str, nonce: &str, fields: &[&str]) -> Option<Hmac<Sha256>> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).ok()?;
    mac.update(DOMAIN.as_bytes());
    for value in [direction, nonce].into_iter().chain(fields.iter().copied()) {
        mac.update(b"\n");
        mac.update(value.as_bytes());
    }
    Some(mac)
}

/// The still budget the attaching app accepts: `LEGACY_STILL_BUDGET` when it
/// names none, else its canonical positive millisecond count. The caller caps it.
pub(super) fn still_max(headers: &HeaderMap) -> Result<Duration, StatusCode> {
    if !headers.contains_key(STILL_MAX) {
        return Ok(super::LEGACY_STILL_BUDGET);
    }
    header(headers, STILL_MAX)
        .and_then(decimal::<u64>)
        .filter(|ms| *ms > 0)
        .map(Duration::from_millis)
        .ok_or(StatusCode::BAD_REQUEST)
}

pub(super) fn proof(headers: &HeaderMap) -> Option<[u8; 32]> {
    let proof = header(headers, PROOF)?;
    if !lower_hex(proof, 64) {
        return None;
    }
    let mut bytes = [0_u8; 32];
    hex::decode_to_slice(proof, &mut bytes).ok()?;
    Some(bytes)
}

pub(super) fn verify(key: &[u8; 32], nonce: &str, proof: &[u8; 32], fields: &[&str]) -> bool {
    mac(key, "app", nonce, fields).is_some_and(|mac| mac.verify_slice(proof).is_ok())
}

pub(super) fn frame(key: &[u8; 32], nonce: &str, event: Option<Event>) -> Option<Frame> {
    let (name, data) = named(event)?;
    let proof = hex::encode(
        mac(key, "bridge", nonce, &["event", name, &data])?
            .finalize()
            .into_bytes(),
    );
    Some(Frame::default().event(name).id(proof).data(data))
}

/// The event's SSE name and its signed JSON data; none for an expired capture.
pub(super) fn named(event: Option<Event>) -> Option<(&'static str, String)> {
    Some(match event {
        None => ("ready", "{}".to_owned()),
        Some(Event::Cancel(id)) => ("cancel", serde_json::json!({ "captureId": id }).to_string()),
        Some(Event::StreamStop(id)) => ("stream_stop", serde_json::json!({ "streamId": id }).to_string()),
        Some(Event::Stream {
            id,
            camera_id,
            interval_ms,
            max_bytes,
            max_ms,
            look,
            look_hz,
            frames,
            video,
        }) => {
            let mut data = serde_json::json!({
                "streamId": id, "cameraId": camera_id, "intervalMs": interval_ms,
                "maxBytes": max_bytes, "maxMs": max_ms,
            });
            if look {
                data["look"] = true.into();
            }
            if let Some(rate) = look_hz {
                data["lookHz"] = rate.into();
            }
            if !frames {
                data["frames"] = false.into();
            }
            if let Some(settings) = video {
                super::video::describe(&mut data, settings);
            }
            ("stream", data.to_string())
        }
        Some(Event::Video { id, fps }) => ("stream_video", super::video::asked(&id, fps).to_string()),
        Some(Event::Capture {
            id,
            camera_id,
            deadline,
            max,
        }) => {
            // The bridge's capture deadline less the result's way back, up to
            // what the app accepts.
            let remaining = deadline
                .checked_duration_since(Instant::now())?
                .saturating_sub(super::RESULT_RESERVE)
                .min(max)
                .as_millis();
            if remaining == 0 {
                return None;
            }
            (
                "capture",
                serde_json::json!({
                    "captureId": id, "cameraId": camera_id, "remainingMs": remaining,
                })
                .to_string(),
            )
        }
    })
}

pub(super) struct Metadata<'a> {
    content_type: &'a str,
    width: &'a str,
    height: &'a str,
    sampled_at: &'a str,
    /// The still's capture report, signed after the body digest when present.
    capture: Option<&'a str>,
}

impl<'a> Metadata<'a> {
    pub(super) fn read(headers: &'a HeaderMap) -> Result<Self, StatusCode> {
        let content_type = header(headers, "content-type").ok_or(StatusCode::UNSUPPORTED_MEDIA_TYPE)?;
        let mut metadata = Self {
            content_type,
            width: "",
            height: "",
            sampled_at: "",
            capture: None,
        };
        match content_type {
            "image/jpeg" => {
                metadata.width = header(headers, WIDTH).ok_or(StatusCode::BAD_REQUEST)?;
                metadata.height = header(headers, HEIGHT).ok_or(StatusCode::BAD_REQUEST)?;
                metadata.sampled_at = header(headers, SAMPLED_AT).ok_or(StatusCode::BAD_REQUEST)?;
                if headers.contains_key(CAPTURE) {
                    metadata.capture = Some(header(headers, CAPTURE).ok_or(StatusCode::BAD_REQUEST)?);
                }
                Ok(metadata)
            }
            "application/json"
                if ![WIDTH, HEIGHT, SAMPLED_AT, CAPTURE]
                    .iter()
                    .any(|name| headers.contains_key(*name)) =>
            {
                Ok(metadata)
            }
            "application/json" => Err(StatusCode::BAD_REQUEST),
            _ => Err(StatusCode::UNSUPPORTED_MEDIA_TYPE),
        }
    }

    pub(super) fn verify(&self, key: &[u8; 32], nonce: &str, proof: &[u8; 32], id: &str, bytes: &[u8]) -> bool {
        let digest = hex::encode(Sha256::digest(bytes));
        let mut fields = vec![
            "result",
            id,
            self.content_type,
            self.width,
            self.height,
            self.sampled_at,
            &digest,
        ];
        fields.extend(self.capture);
        verify(key, nonce, proof, &fields)
    }

    pub(super) fn result(&self, bytes: Bytes) -> Option<Result<Sample, CaptureError>> {
        if self.content_type == "application/json" {
            return Some(Err(failure(&bytes)?));
        }
        let width = decimal::<u32>(self.width).filter(|value| (1..=1920).contains(value))?;
        let height = decimal::<u32>(self.height).filter(|value| (1..=1080).contains(value))?;
        let millis = decimal::<i64>(self.sampled_at).and_then(|ms| u64::try_from(ms).ok())?;
        let sampled_at = SystemTime::UNIX_EPOCH.checked_add(Duration::from_millis(millis))?;
        let capture = match self.capture {
            Some(text) => Some(CaptureReport::parse(text)?),
            None => None,
        };
        Some(Ok(Sample {
            jpeg: bytes.into(),
            width,
            height,
            sampled_at,
            capture,
        }))
    }
}

pub(super) fn decimal<T: std::str::FromStr + ToString>(text: &str) -> Option<T> {
    let value: T = text.parse().ok()?;
    (value.to_string() == text).then_some(value)
}

/// The app's fixed failure code, as a still result or a stream end report.
pub(super) fn failure(bytes: &[u8]) -> Option<CaptureError> {
    Some(serde_json::from_slice::<Failure>(bytes).ok()?.error.into())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Failure {
    error: ErrorCode,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ErrorCode {
    Busy,
    PermissionDenied,
    CameraError,
    Timeout,
}

impl From<ErrorCode> for CaptureError {
    fn from(error: ErrorCode) -> Self {
        match error {
            ErrorCode::Busy => Self::Busy,
            ErrorCode::PermissionDenied => Self::PermissionDenied,
            ErrorCode::CameraError => Self::Camera,
            ErrorCode::Timeout => Self::Timeout,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_wire_matches_shared_mac_vectors() {
        let key = Sha256::digest(b"synthetic-screen-pair").into();
        let nonce = "0123456789abcdef0123456789abcdef";
        for line in include_str!("../../../../tests/echo-screen/camera-vectors.tsv").lines() {
            let mut fields = line.split('\t');
            let expected = fields.next().unwrap();
            let direction = fields.next().unwrap();
            let signed: Vec<_> = fields.collect();
            let calculated = mac(&key, direction, nonce, &signed).unwrap().finalize().into_bytes();
            assert_eq!(hex::encode(calculated), expected);
        }
    }

    #[test]
    fn camera_wire_reads_the_apps_still_budget_or_the_legacy_one() {
        let mut headers = HeaderMap::new();
        assert_eq!(still_max(&headers), Ok(super::super::LEGACY_STILL_BUDGET));
        headers.insert(STILL_MAX, "10000".parse().unwrap());
        assert_eq!(still_max(&headers), Ok(Duration::from_millis(10_000)));
        for rejected in ["0", "010000", "+10000", "10000ms", ""] {
            headers.insert(STILL_MAX, rejected.parse().unwrap());
            assert_eq!(still_max(&headers), Err(StatusCode::BAD_REQUEST), "{rejected:?}");
        }
        headers.insert(STILL_MAX, "6000".parse().unwrap());
        headers.append(STILL_MAX, "6000".parse().unwrap());
        assert_eq!(still_max(&headers), Err(StatusCode::BAD_REQUEST));
    }

    #[test]
    fn camera_wire_rejects_noncanonical_dimensions_or_strict_error_variants() {
        let mut headers = HeaderMap::new();
        headers.insert("content-type", "image/jpeg".parse().unwrap());
        headers.insert(HEIGHT, "1080".parse().unwrap());
        headers.insert(SAMPLED_AT, "125".parse().unwrap());
        for rejected in ["0", "01920", "1921", "+10"] {
            headers.insert(WIDTH, rejected.parse().unwrap());
            assert!(
                Metadata::read(&headers)
                    .unwrap()
                    .result(Bytes::from_static(b"synthetic"))
                    .is_none()
            );
        }
        headers.insert(WIDTH, "1920".parse().unwrap());
        let accepted = Metadata::read(&headers)
            .unwrap()
            .result(Bytes::from_static(b"synthetic"))
            .unwrap()
            .unwrap();
        assert_eq!((accepted.width, accepted.height), (1920, 1080));
        assert_eq!(accepted.jpeg, b"synthetic");
        headers.clear();
        headers.insert("content-type", "application/json".parse().unwrap());
        let parser = Metadata::read(&headers).unwrap();
        assert!(matches!(
            parser.result(Bytes::from_static(br#"{"error":"busy"}"#)),
            Some(Err(CaptureError::Busy))
        ));
        for rejected in [
            br#"{"error":"busy","extra":true}"#.as_slice(),
            br#"{"error":"busy","error":"timeout"}"#.as_slice(),
            br#"{"error":"unavailable"}"#.as_slice(),
        ] {
            assert!(parser.result(Bytes::from_static(rejected)).is_none());
        }
    }

    #[test]
    fn camera_wire_signs_the_capture_report_and_refuses_it_stripped_or_changed() {
        let key: [u8; 32] = Sha256::digest(b"synthetic-screen-pair").into();
        let vectors = include_str!("../../../../tests/echo-screen/camera-vectors.tsv");
        let line = vectors.lines().find(|line| line.split('\t').count() == 10).unwrap();
        let fields: Vec<_> = line.split('\t').collect();
        let (nonce, report) = (fields[3], fields[9]);
        let mut proof = [0_u8; 32];
        hex::decode_to_slice(fields[0], &mut proof).unwrap();
        let jpeg = [0xFF_u8, 0xD8, 0xFF, 0xD9];
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("content-type", fields[4]),
            (WIDTH, fields[5]),
            (HEIGHT, fields[6]),
            (SAMPLED_AT, fields[7]),
        ] {
            headers.insert(name, value.parse().unwrap());
        }
        let stripped = Metadata::read(&headers).unwrap();
        assert!(!stripped.verify(&key, nonce, &proof, nonce, &jpeg));
        headers.insert(CAPTURE, report.parse().unwrap());
        let signed = Metadata::read(&headers).unwrap();
        assert!(signed.verify(&key, nonce, &proof, nonce, &jpeg));
        let sample = signed
            .result(Bytes::from_static(&[0xFF, 0xD8, 0xFF, 0xD9]))
            .unwrap()
            .unwrap();
        let capture = sample.capture.unwrap();
        assert_eq!(
            (capture.ae, capture.frames, capture.source_width),
            ("converged", 7, 2560)
        );
        headers.insert(CAPTURE, report.replace("frames=7", "frames=8").parse().unwrap());
        assert!(
            !Metadata::read(&headers)
                .unwrap()
                .verify(&key, nonce, &proof, nonce, &jpeg)
        );
        headers.insert(CAPTURE, "ae=bright".parse().unwrap());
        assert!(
            Metadata::read(&headers)
                .unwrap()
                .result(Bytes::from_static(b"x"))
                .is_none()
        );
        headers.append(CAPTURE, report.parse().unwrap());
        assert_eq!(Metadata::read(&headers).err(), Some(StatusCode::BAD_REQUEST));
        headers.clear();
        headers.insert("content-type", "application/json".parse().unwrap());
        headers.insert(CAPTURE, report.parse().unwrap());
        assert_eq!(Metadata::read(&headers).err(), Some(StatusCode::BAD_REQUEST));
    }

    #[test]
    fn camera_wire_signs_the_decoded_size_and_luma_with_the_capture_report() {
        let key: [u8; 32] = Sha256::digest(b"synthetic-screen-pair").into();
        let vectors = include_str!("../../../../tests/echo-screen/camera-vectors.tsv");
        let line = vectors.lines().find(|line| line.contains(";luma_sd=")).unwrap();
        let fields: Vec<_> = line.split('\t').collect();
        let mut proof = [0_u8; 32];
        hex::decode_to_slice(fields[0], &mut proof).unwrap();
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("content-type", fields[4]),
            (WIDTH, fields[5]),
            (HEIGHT, fields[6]),
            (SAMPLED_AT, fields[7]),
            (CAPTURE, fields[9]),
        ] {
            headers.insert(name, value.parse().unwrap());
        }
        let jpeg = [0xFF_u8, 0xD8, 0xFF, 0xD9];
        let signed = Metadata::read(&headers).unwrap();
        assert!(signed.verify(&key, fields[3], &proof, fields[3], &jpeg));
        let sample = signed.result(Bytes::copy_from_slice(&jpeg)).unwrap().unwrap();
        let image = sample.capture.unwrap().image.unwrap();
        assert_eq!(
            (
                image.decoded_width,
                image.decoded_height,
                image.luma_mean,
                image.luma_sd
            ),
            (1440, 1080, 118, 52)
        );
        let changed = fields[9].replace("luma_mean=118", "luma_mean=119");
        headers.insert(CAPTURE, changed.parse().unwrap());
        assert!(
            !Metadata::read(&headers)
                .unwrap()
                .verify(&key, fields[3], &proof, fields[3], &jpeg)
        );
    }
}
