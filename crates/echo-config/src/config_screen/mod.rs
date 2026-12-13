//! Offline screen-pack configuration and settings identifier validation.
use crate::{BridgeConfig, CaptionReadings, ConfigError, ScreenConfig, config_decode::Fields};
use toml::de::DeValue as Value;

/// One pinned archive. URLs and digests are data, never diagnostic text.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenPackDownload {
    pub url: String,
    pub sha256: String,
}

/// Measured on the real Echo: sound is heard 60 to 80 ms after a frame's place
/// in the queue, and the page draws a still about 35 ms after it is due.
const MOUTH_DELAY_MS: u16 = 40;
const MOUTH_DELAY_MAX_MS: u16 = 1000;
const CAPTION_LINGER_MS: u32 = 2500;
/// Every key the `[screen]` table accepts.
pub(super) const KEYS: &[&str] = &[
    "listen",
    "pairing_token_file",
    "packs",
    "mouth_delay_ms",
    "captions",
    "caption_readings",
    "caption_linger_ms",
    "surface_idle_seconds",
    "clock",
    "faces_from_transcript",
];
const CAPTION_LINGER_MAX_MS: u32 = 60_000;
/// An agent surface with no touch closes after five minutes (design 4.4).
const SURFACE_IDLE_SECONDS: u32 = 300;

pub(super) fn decode(value: Value<'_>) -> Result<ScreenConfig, ConfigError> {
    let mut f = Fields::new(value, "screen")?;
    let listen: String = f.optional("listen")?.unwrap_or_else(|| "0.0.0.0:16900".into());
    let result = ScreenConfig {
        listen: listen
            .parse()
            .map_err(|_| ConfigError::new("screen.listen", "expected socket address"))?,
        pairing_token_file: f.required("pairing_token_file")?,
        packs: f.optional("packs")?.unwrap_or_default(),
        mouth_delay_ms: f.optional("mouth_delay_ms")?.unwrap_or(MOUTH_DELAY_MS),
        captions: f.optional("captions")?.unwrap_or(true),
        caption_readings: f.optional("caption_readings")?.unwrap_or(CaptionReadings::Auto),
        caption_linger_ms: f.optional("caption_linger_ms")?.unwrap_or(CAPTION_LINGER_MS),
        surface_idle_seconds: f.optional("surface_idle_seconds")?.unwrap_or(SURFACE_IDLE_SECONDS),
        clock: f.optional("clock")?.unwrap_or(true),
        faces_from_transcript: f.optional("faces_from_transcript")?.unwrap_or(true),
    };
    f.finish()?;
    Ok(result)
}

pub(super) fn validate(config: &BridgeConfig) -> Result<(), ConfigError> {
    if config.screen.mouth_delay_ms > MOUTH_DELAY_MAX_MS {
        return Err(ConfigError::new("screen.mouth_delay_ms", "must be at most 1000"));
    }
    if config.screen.caption_linger_ms > CAPTION_LINGER_MAX_MS {
        return Err(ConfigError::new("screen.caption_linger_ms", "must be at most 60000"));
    }
    if config.screen.surface_idle_seconds == 0 {
        return Err(ConfigError::new("screen.surface_idle_seconds", "must be at least 1"));
    }
    if !config.screen.packs.is_empty() && config.home.is_none() {
        return Err(ConfigError::new("screen.packs", "requires home.dir"));
    }
    for (index, pack) in config.screen.packs.iter().enumerate() {
        let field = format!("screen.packs[{index}]");
        if !pack
            .url
            .get(..8)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
            || pack.url.contains('#')
            || !crate::config_validate::http_url(&pack.url)
        {
            return Err(ConfigError::new(
                format!("{field}.url"),
                "expected HTTPS URL without credentials or fragment",
            ));
        }
        if pack.sha256.len() != 64 || !pack.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(ConfigError::new(
                format!("{field}.sha256"),
                "expected 64 hexadecimal digits",
            ));
        }
    }
    Ok(())
}

pub(super) fn selection(value: &str) -> Result<(), ConfigError> {
    if value.is_empty() {
        return Ok(());
    }
    let (name, version) = value
        .split_once('@')
        .map_or((value, None), |(name, version)| (name, Some(version)));
    let name_valid = name.len() <= 48
        && name.bytes().next().is_some_and(|byte| byte.is_ascii_lowercase())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    if !name_valid || version.is_some_and(|version| !valid_version(version)) {
        return Err(ConfigError::new(
            "screen_pack",
            "expected pack name or name@version, or empty to disable",
        ));
    }
    Ok(())
}

fn valid_version(version: &str) -> bool {
    let (release, prerelease) = version
        .split_once('-')
        .map_or((version, None), |(release, pre)| (release, Some(pre)));
    let parts: Vec<_> = release.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        && prerelease.is_none_or(|pre| {
            pre.split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        })
}
