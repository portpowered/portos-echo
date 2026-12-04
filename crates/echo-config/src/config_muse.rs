//! Offline Muse configuration. Paths are literal and never opened here.
use crate::{BridgeConfig, ConfigError, config_decode::Fields};
use std::path::PathBuf;

/// Where the in-process Muse link keeps its private pairing and task state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MuseConfig {
    /// A private directory for `pairing.json` and `tasks.json`; the bridge creates it.
    pub state_dir: PathBuf,
    /// PEM roots that replace the system roots for Muse; tests and private deployments only.
    pub ca_file: Option<PathBuf>,
}

/// The daemon-era keys. They load with one warning each and do nothing.
const RETIRED: [&str; 2] = ["url", "credential_file"];

pub(crate) const RETIRED_MESSAGE: &str = "retired and ignored; pair with echo-bridge import-muse";

/// Muse is on only when the section names its state directory.
pub(super) fn decode(
    value: Option<toml::de::DeValue<'_>>,
    warnings: &mut Vec<ConfigError>,
) -> Result<Option<MuseConfig>, ConfigError> {
    let Some(value) = value else { return Ok(None) };
    let mut fields = Fields::new(value, "muse")?;
    // Literal keys keep the docs lint's config coverage able to read them.
    let retired: [Option<toml::Value>; 2] = [
        fields.compatibility_value("url")?,
        fields.compatibility_value("credential_file")?,
    ];
    for (key, present) in RETIRED.into_iter().zip(retired) {
        if present.is_some() {
            warnings.push(ConfigError::new(format!("muse.{key}"), RETIRED_MESSAGE));
        }
    }
    let state_dir: Option<PathBuf> = fields.optional("state_dir")?;
    let ca_file = fields.optional("ca_file")?;
    fields.finish()?;
    let Some(state_dir) = state_dir else {
        warnings.push(ConfigError::new("muse.state_dir", "missing; Muse stays off"));
        return Ok(None);
    };
    Ok(Some(MuseConfig { state_dir, ca_file }))
}

pub(super) fn validate(config: &BridgeConfig) -> Result<(), ConfigError> {
    let Some(muse) = &config.muse else {
        return Ok(());
    };
    // Device paths are POSIX paths whatever host validates them.
    if !muse.state_dir.to_str().is_some_and(|path| path.starts_with('/')) {
        return Err(ConfigError::new("muse.state_dir", "expected absolute path"));
    }
    if muse
        .ca_file
        .as_ref()
        .is_some_and(|path| path.to_str().is_none_or(|value| value.trim().is_empty()))
    {
        return Err(ConfigError::new("muse.ca_file", "expected nonempty path"));
    }
    Ok(())
}
