//! The still's capture report: fixed words and numbers, never pixels.
//!
//! The app sends it in one optional header, signed as the last field of the
//! result proof. An app without the header still verifies; a header that was
//! added, removed or changed in transit fails the proof.
use super::wire::decimal;
use serde::Serialize;

pub(super) const CAPTURE: &str = "x-echo-camera-capture";
const MAX_TEXT: usize = 256;
const MAX_MS: u32 = 60_000;
const MAX_FRAMES: u32 = 1_000;
const MAX_SOURCE: u32 = 8_192;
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
/// Why the warm-up ended: exposure settled, the frame cap, or the still's time reserve.
const WARMUP: [&str; 3] = ["converged", "frames", "reserve"];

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
}

impl CaptureReport {
    /// The exact field order the app writes; anything else is refused.
    pub(super) fn parse(text: &str) -> Option<Self> {
        if text.len() > MAX_TEXT {
            return None;
        }
        let mut fields = text.split(';').map(|field| field.split_once('='));
        let mut next = |key: &str| match fields.next() {
            Some(Some((name, value))) if name == key => Some(value),
            _ => None,
        };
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
        let source = |text| decimal::<u32>(text).filter(|value| (1..=MAX_SOURCE).contains(value));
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
            source_width: source(width)?,
            source_height: source(height)?,
        };
        let ordered = times.windows(2).all(|pair| pair[0] <= pair[1]);
        (fields.next().is_none() && ordered).then_some(report)
    }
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
            format!("{REPORT}{}", " ".repeat(MAX_TEXT)),
            String::new(),
        ];
        for text in rejected {
            assert_eq!(CaptureReport::parse(&text), None, "{text}");
        }
    }
}
