use crate::{ConfigError, config_decode::Fields};
use std::time::Duration;

/// The `[vision]` keys, for the schema walk. `fps_speaking` and `fps_idle`
/// are retired (owner, 2026-12-08): read, warned about and ignored.
pub(crate) const KEYS: &[&str] = &[
    "stream",
    "fps",
    "fps_speaking",
    "fps_idle",
    "keep_frames",
    "max_frame_bytes",
];
const RETIRED: [&str; 2] = ["fps_speaking", "fps_idle"];
/// The camera stream accepts one frame per 100 ms at most and per minute at least.
const FPS: std::ops::RangeInclusive<f64> = (1.0 / 60.0)..=10.0;
const KEEP: std::ops::RangeInclusive<usize> = 1..=10;
const FRAME_BYTES: std::ops::RangeInclusive<usize> = 4_096..=262_144;

/// The camera view a realtime call sees as sampled JPEG frames. Off by default.
/// The rate is kept as a send interval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisionConfig {
    pub stream: bool,
    /// The send interval, whatever the user's speech (`fps`, default 1.0).
    pub interval: Duration,
    /// How many frames stay in the conversation; older ones are deleted. At
    /// the default rate this is the call's seconds of visual memory.
    pub keep_frames: usize,
    /// The most bytes one JPEG may hold before the data channel's own limit.
    pub max_frame_bytes: usize,
}

impl Default for VisionConfig {
    fn default() -> Self {
        Self {
            stream: false,
            interval: Duration::from_secs(1),
            keep_frames: 3,
            max_frame_bytes: 61_440,
        }
    }
}

pub(crate) fn decode(
    value: Option<toml::de::DeValue<'_>>,
    warnings: &mut Vec<ConfigError>,
) -> Result<VisionConfig, ConfigError> {
    let defaults = VisionConfig::default();
    let Some(value) = value else {
        return Ok(defaults);
    };
    let mut fields = Fields::new(value, "vision")?;
    let stream = fields.optional("stream")?.unwrap_or(defaults.stream);
    let interval = match fields.optional::<f64>("fps")? {
        None => defaults.interval,
        Some(fps) if FPS.contains(&fps) => Duration::from_secs_f64(1.0 / fps),
        Some(_) => {
            return Err(ConfigError::new(
                "vision.fps",
                "expected frames per second from 1/60 to 10",
            ));
        }
    };
    for key in RETIRED {
        if fields.discard(key) {
            warnings.push(ConfigError::new(
                format!("vision.{key}"),
                "deprecated and ignored; vision.fps sets the one rate",
            ));
        }
    }
    let keep_frames = fields.optional("keep_frames")?.unwrap_or(defaults.keep_frames);
    let max_frame_bytes = fields.optional("max_frame_bytes")?.unwrap_or(defaults.max_frame_bytes);
    fields.finish()?;
    if !KEEP.contains(&keep_frames) {
        return Err(ConfigError::new("vision.keep_frames", "expected 1 to 10 frames"));
    }
    if !FRAME_BYTES.contains(&max_frame_bytes) {
        return Err(ConfigError::new(
            "vision.max_frame_bytes",
            "expected 4096 to 262144 bytes",
        ));
    }
    Ok(VisionConfig {
        stream,
        interval,
        keep_frames,
        max_frame_bytes,
    })
}
