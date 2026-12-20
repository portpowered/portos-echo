//! The still's capture report: fixed words and numbers, never pixels.
//!
//! The app sends it in one optional header, signed as the last field of the
//! result proof. An app without the header still verifies; a header that was
//! added, removed or changed in transit fails the proof. A newer app ends the
//! report with the sent JPEG decoded back on the device: its pixel size and the
//! mean and spread of its luma, which an older app leaves out. A newer app still
//! then names the camera it opened: its id, facing, Camera2 hardware level and
//! the JPEG sizes it advertises, largest first, so a self-check on an unknown
//! Echo says what the camera offered and what the app chose.
use super::wire::decimal;
use serde::Serialize;

pub(super) const CAPTURE: &str = "x-echo-camera-capture";
const MAX_TEXT: usize = 768;
const MAX_MS: u32 = 60_000;
const MAX_FRAMES: u32 = 1_000;
const MAX_SOURCE: u32 = 8_192;
/// Luma is 8-bit, so its standard deviation is at most half the range.
const MAX_LUMA_SD: u8 = 128;
/// The app sends at most this many advertised sizes (`CameraDescription.MAX_SIZES`).
const MAX_SIZES: usize = 16;
const MAX_CAMERA_ID: usize = 16;
/// `LENS_FACING` and `INFO_SUPPORTED_HARDWARE_LEVEL` as the app names them.
const FACING: [&str; 4] = ["front", "back", "external", "unknown"];
const LEVEL: [&str; 6] = ["limited", "full", "legacy", "level_3", "external", "unknown"];
/// Camera2 `CONTROL_AE_STATE` names, plus `unknown` when the HAL omits it.
const AE: [&str; 7] = [
    "inactive",
    "searching",
    "converged",
    "locked",
    "flash_required",
    "precapture",
    "unknown",
];
/// Why the warm-up ended: exposure settled, the frame cap, or the still's time reserve. `none`: a
/// LEGACY camera refused the warm-up beside the JPEG, so the JPEG ran alone with no warm-up.
const WARMUP: [&str; 4] = ["converged", "frames", "reserve", "none"];

/// Times are milliseconds since the app started this capture.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct CaptureReport {
    pub ae: &'static str,
    pub warmup: &'static str,
    pub frames: u32,
    pub exposure_ns: u64,
    pub iso: u32,
    pub open_ms: u32,
    pub configured_ms: u32,
    pub settled_ms: u32,
    pub captured_ms: u32,
    pub encoded_ms: u32,
    pub source_width: u32,
    pub source_height: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<ImageHealth>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera: Option<CameraDescription>,
}

/// The camera the app opened and the JPEG sizes it advertises (`WxH`, largest first).
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct CameraDescription {
    pub camera_id: String,
    pub facing: &'static str,
    pub level: &'static str,
    pub jpeg_sizes: Vec<String>,
}

/// The sent JPEG as the app decoded it: pixel size, and BT.601 luma mean and
/// standard deviation over a sample grid, both rounded down.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct ImageHealth {
    pub decoded_width: u32,
    pub decoded_height: u32,
    pub luma_mean: u8,
    pub luma_sd: u8,
}

impl CaptureReport {
    /// The exact field order the app writes; anything else is refused.
    pub(super) fn parse(text: &str) -> Option<Self> {
        if text.len() > MAX_TEXT {
            return None;
        }
        let mut fields = text.split(';').map(|field| field.split_once('='));
        let mut next = |key: &str| take(&mut fields, key);
        let ae = word(next("ae")?, &AE)?;
        let warmup = word(next("warmup")?, &WARMUP)?;
        let frames = decimal::<u32>(next("frames")?).filter(|frames| *frames <= MAX_FRAMES)?;
        let exposure_ns = decimal(next("exposure_ns")?)?;
        let iso = decimal(next("iso")?)?;
        let mut times = [0_u32; 5];
        for (time, key) in times
            .iter_mut()
            .zip(["open_ms", "configured_ms", "settled_ms", "captured_ms", "encoded_ms"])
        {
            *time = decimal::<u32>(next(key)?).filter(|ms| *ms <= MAX_MS)?;
        }
        let (width, height) = next("source")?.split_once('x')?;
        let mut field = fields.next();
        let image = match field {
            Some(Some(("decoded", decoded))) => {
                let image = ImageHealth::parse(decoded, &mut fields)?;
                field = fields.next();
                Some(image)
            }
            _ => None,
        };
        let camera = match field {
            None => None,
            Some(Some(("camera", id))) => Some(CameraDescription::parse(id, &mut fields)?),
            Some(_) => return None,
        };
        let report = Self {
            ae,
            warmup,
            frames,
            exposure_ns,
            iso,
            open_ms: times[0],
            configured_ms: times[1],
            settled_ms: times[2],
            captured_ms: times[3],
            encoded_ms: times[4],
            source_width: size(width)?,
            source_height: size(height)?,
            image,
            camera,
        };
        let ordered = times.windows(2).all(|pair| pair[0] <= pair[1]);
        (fields.next().is_none() && ordered).then_some(report)
    }
}

impl ImageHealth {
    /// `decoded=WxH;luma_mean=N;luma_sd=N`, after the `decoded` key was read.
    fn parse<'a>(decoded: &str, fields: &mut impl Iterator<Item = Option<(&'a str, &'a str)>>) -> Option<Self> {
        let (width, height) = decoded.split_once('x')?;
        Some(Self {
            decoded_width: size(width)?,
            decoded_height: size(height)?,
            luma_mean: decimal::<u8>(take(fields, "luma_mean")?)?,
            luma_sd: decimal::<u8>(take(fields, "luma_sd")?).filter(|sd| *sd <= MAX_LUMA_SD)?,
        })
    }
}

impl CameraDescription {
    /// `camera=ID;facing=W;level=W;jpeg_sizes=WxH,...`, after the `camera` key was read.
    fn parse<'a>(id: &str, fields: &mut impl Iterator<Item = Option<(&'a str, &'a str)>>) -> Option<Self> {
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-');
        if id.is_empty() || id.len() > MAX_CAMERA_ID || !id.bytes().all(plain) {
            return None;
        }
        let facing = word(take(fields, "facing")?, &FACING)?;
        let level = word(take(fields, "level")?, &LEVEL)?;
        let mut jpeg_sizes = Vec::new();
        for pair in take(fields, "jpeg_sizes")?.split(',') {
            let (width, height) = pair.split_once('x')?;
            jpeg_sizes.push(format!("{}x{}", size(width)?, size(height)?));
        }
        (jpeg_sizes.len() <= MAX_SIZES).then(|| Self {
            camera_id: id.to_owned(),
            facing,
            level,
            jpeg_sizes,
        })
    }
}

/// The next field's value when its key is exactly `key`.
fn take<'a>(fields: &mut impl Iterator<Item = Option<(&'a str, &'a str)>>, key: &str) -> Option<&'a str> {
    match fields.next() {
        Some(Some((name, value))) if name == key => Some(value),
        _ => None,
    }
}

fn size(text: &str) -> Option<u32> {
    decimal::<u32>(text).filter(|value| (1..=MAX_SOURCE).contains(value))
}

fn word(text: &str, words: &[&'static str]) -> Option<&'static str> {
    words.iter().copied().find(|word| *word == text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = "ae=converged;warmup=converged;frames=7;exposure_ns=33333333;iso=400;\
        open_ms=120;configured_ms=310;settled_ms=820;captured_ms=1150;encoded_ms=1400;source=2560x1920";

    #[test]
    fn camera_capture_report_parses_only_the_exact_fields() {
        let report = CaptureReport::parse(REPORT).unwrap();
        assert_eq!(
            serde_json::to_value(&report).unwrap(),
            serde_json::json!({"ae":"converged","warmup":"converged","frames":7,"exposure_ns":33_333_333,
                "iso":400,"open_ms":120,"configured_ms":310,"settled_ms":820,"captured_ms":1150,
                "encoded_ms":1400,"source_width":2560,"source_height":1920})
        );
        let rejected = [
            REPORT.replace("ae=converged", "ae=bright"),
            REPORT.replace("warmup=converged", "warmup=never"),
            REPORT.replace("frames=7", "frames=07"),
            REPORT.replace("frames=7", "frames=1001"),
            REPORT.replace("iso=400;", ""),
            REPORT.replace("iso=400", "iso=-1"),
            REPORT.replace("settled_ms=820", "settled_ms=60001"),
            REPORT.replace("settled_ms=820", "settled_ms=1500"),
            REPORT.replace("source=2560x1920", "source=2560"),
            REPORT.replace("source=2560x1920", "source=0x1920"),
            REPORT.replace("ae=converged;warmup=converged", "warmup=converged;ae=converged"),
            format!("{REPORT};extra=1"),
            format!("{REPORT};decoded=1440x1080"),
            format!("{REPORT};decoded=1440x1080;luma_mean=118"),
            format!("{REPORT};decoded=0x1080;luma_mean=118;luma_sd=52"),
            format!("{REPORT};decoded=1440x1080;luma_mean=256;luma_sd=52"),
            format!("{REPORT};decoded=1440x1080;luma_mean=118;luma_sd=129"),
            format!("{REPORT};decoded=1440x1080;luma_sd=52;luma_mean=118"),
            format!("{REPORT};decoded=1440x1080;luma_mean=118;luma_sd=52;extra=1"),
            format!("{REPORT}{}", " ".repeat(MAX_TEXT)),
            String::new(),
        ];
        for text in rejected {
            assert_eq!(CaptureReport::parse(&text), None, "{text}");
        }
    }

    #[test]
    fn camera_capture_report_names_the_opened_camera_and_its_advertised_sizes() {
        let camera = ";camera=0;facing=front;level=legacy;jpeg_sizes=1600x1200,1280x960,640x480";
        let decoded = ";decoded=1440x1080;luma_mean=118;luma_sd=52";
        for text in [format!("{REPORT}{decoded}{camera}"), format!("{REPORT}{camera}")] {
            let report = CaptureReport::parse(&text).unwrap();
            assert_eq!(
                serde_json::to_value(&report).unwrap()["camera"],
                serde_json::json!({"camera_id":"0","facing":"front","level":"legacy",
                    "jpeg_sizes":["1600x1200","1280x960","640x480"]}),
                "{text}"
            );
        }
        let many = vec!["8x6"; MAX_SIZES + 1].join(",");
        let rejected = [
            format!("{REPORT}{camera};extra=1"),
            format!("{REPORT}{camera}{decoded}"),
            format!("{REPORT};camera=0;level=legacy;facing=front;jpeg_sizes=640x480"),
            format!("{REPORT};camera=0;facing=up;level=legacy;jpeg_sizes=640x480"),
            format!("{REPORT};camera=0;facing=front;level=super;jpeg_sizes=640x480"),
            format!("{REPORT};camera=0 1;facing=front;level=legacy;jpeg_sizes=640x480"),
            format!("{REPORT};camera=;facing=front;level=legacy;jpeg_sizes=640x480"),
            format!("{REPORT};camera=0;facing=front;level=legacy;jpeg_sizes="),
            format!("{REPORT};camera=0;facing=front;level=legacy;jpeg_sizes=640x0"),
            format!("{REPORT};camera=0;facing=front;level=legacy;jpeg_sizes={many}"),
        ];
        for text in rejected {
            assert_eq!(CaptureReport::parse(&text), None, "{text}");
        }
        let full = format!(
            "{REPORT};camera=1;facing=unknown;level=full;jpeg_sizes={}",
            vec!["8192x8192"; MAX_SIZES].join(",")
        );
        assert_eq!(
            CaptureReport::parse(&full).unwrap().camera.unwrap().jpeg_sizes.len(),
            MAX_SIZES
        );
    }

    #[test]
    fn camera_capture_report_accepts_a_legacy_still_taken_without_warm_up() {
        let text = REPORT.replace("warmup=converged;frames=7", "warmup=none;frames=0");
        let report = CaptureReport::parse(&text).unwrap();
        assert_eq!((report.warmup, report.frames), ("none", 0));
    }

    #[test]
    fn camera_capture_report_carries_the_decoded_size_and_luma_when_the_app_sends_them() {
        let text = format!("{REPORT};decoded=1440x1080;luma_mean=118;luma_sd=52");
        let report = CaptureReport::parse(&text).unwrap();
        assert_eq!(
            report.image,
            Some(ImageHealth {
                decoded_width: 1440,
                decoded_height: 1080,
                luma_mean: 118,
                luma_sd: 52
            })
        );
        let row = serde_json::to_value(&report).unwrap();
        assert_eq!(
            row["image"],
            serde_json::json!({"decoded_width":1440,"decoded_height":1080,"luma_mean":118,"luma_sd":52})
        );
        assert_eq!(
            serde_json::to_value(CaptureReport::parse(REPORT).unwrap())
                .unwrap()
                .get("image"),
            None
        );
        let edges = format!("{REPORT};decoded=1x1;luma_mean=255;luma_sd=128");
        assert!(CaptureReport::parse(&edges).is_some());
    }
}
