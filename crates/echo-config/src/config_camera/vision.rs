use crate::{ConfigError, config_decode::Fields};
use std::time::Duration;

/// The `[vision]` keys, for the schema walk.
pub(crate) const KEYS: &[&str] = &["stream", "fps_speaking", "fps_idle", "keep_frames", "max_frame_bytes"];
/// The camera stream accepts one frame per 100 ms at most and per minute at least.
const FPS: std::ops::RangeInclusive<f64> = (1.0 / 60.0)..=10.0;
const KEEP: std::ops::RangeInclusive<usize> = 1..=10;
const FRAME_BYTES: std::ops::RangeInclusive<usize> = 4_096..=262_144;

/// The camera view a realtime call sees as sampled JPEG frames. Off by default.
/// Rates are kept as send intervals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisionConfig {
    pub stream: bool,
    /// The send interval while the user speaks (`fps_speaking`, default 1.0).
    pub speaking_interval: Duration,
    /// The send interval otherwise (`fps_idle`, default 0.33).
    pub idle_interval: Duration,
    /// How many frames stay in the conversation; older ones are deleted.
    pub keep_frames: usize,
    /// The most bytes one JPEG may hold before the data channel's own limit.
    pub max_frame_bytes: usize,
}

impl Default for VisionConfig {
    fn default() -> Self {
        Self {
            stream: false,
            speaking_interval: interval(1.0),
            idle_interval: interval(0.33),
            keep_frames: 3,
            max_frame_bytes: 61_440,
        }
    }
}

fn interval(fps: f64) -> Duration {
    Duration::from_secs_f64(1.0 / fps)
}

pub(crate) fn decode(value: Option<toml::de::DeValue<'_>>) -> Result<VisionConfig, ConfigError> {
    let defaults = VisionConfig::default();
    let Some(value) = value else {
        return Ok(defaults);
    };
    let mut fields = Fields::new(value, "vision")?;
    let stream = fields.optional("stream")?.unwrap_or(defaults.stream);
    let rate = |fields: &mut Fields<'_>, key: &str, default: Duration| -> Result<Duration, ConfigError> {
        match fields.optional::<f64>(key)? {
            None => Ok(default),
            Some(fps) if FPS.contains(&fps) => Ok(interval(fps)),
            Some(_) => Err(ConfigError::new(
                format!("vision.{key}"),
                "expected frames per second from 1/60 to 10",
            )),
        }
    };
    let speaking_interval = rate(&mut fields, "fps_speaking", defaults.speaking_interval)?;
    let idle_interval = rate(&mut fields, "fps_idle", defaults.idle_interval)?;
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
        speaking_interval,
        idle_interval,
        keep_frames,
        max_frame_bytes,
    })
}
