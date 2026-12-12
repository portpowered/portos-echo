//! What embedded Codex must find in its process environment for a config: the
//! configured trust bundle and `CODEX_HOME`. The operator installs it before
//! Codex starts (`codex_host::prepare_codex_env` in `echo-bridge`); it lives
//! here because the boot state and the connection tokens follow the same
//! `CODEX_HOME` (ADR 0056).
use crate::Error;
use echo_config::CodexConfig;
use std::{ffi::OsString, path::Path};

/// The variable embedded Codex resolves its MCP OAuth token store
/// (`.credentials.json`) and the store's locks from. Codex reads it from the
/// process environment, never from the home it is configured with.
pub const CODEX_HOME: &str = "CODEX_HOME";

/// What embedded Codex must find in the environment for this config.
/// `CODEX_HOME` is the configured `codex.home` in both live modes: API-key
/// mode configures the app server with the `<home>-api-key` sibling, but its
/// MCP tokens still follow `CODEX_HOME`, so connection tokens, disconnect and
/// last-good all use one directory. A home whose parent is missing cannot be
/// reserved (the supervisor refuses it), so there is nothing to point Codex at.
///
/// # Errors
/// `Error::CodexCaFile` when the configured CA bundle cannot be admitted.
pub fn codex_env(config: &CodexConfig) -> Result<Vec<(&'static str, OsString)>, Error> {
    let Some(home) = &config.home else {
        return Ok(Vec::new());
    };
    let mut vars = Vec::new();
    if let Some(path) = &config.ca_file {
        let bundle = certificates(path)?;
        let pem = std::fs::read(path).map_err(|_| Error::CodexCaFile)?;
        if reqwest::Certificate::from_pem_bundle(&pem)
            .map_err(|_| Error::CodexCaFile)?
            .is_empty()
        {
            return Err(Error::CodexCaFile);
        }
        vars.push(("CODEX_CA_CERTIFICATE", bundle.into()));
    }
    if home.parent().is_some_and(Path::is_dir) {
        vars.push((CODEX_HOME, home.clone().into_os_string()));
    }
    Ok(vars)
}

/// Runtime admission of `codex.ca_file`: an absolute, existing regular file.
///
/// # Errors
/// `Error::CodexCaFile` when the path is relative, missing or not a regular file.
pub fn certificates(path: &Path) -> Result<String, Error> {
    let metadata = path.metadata().map_err(|_| Error::CodexCaFile)?;
    if !path.is_absolute() || !metadata.is_file() {
        return Err(Error::CodexCaFile);
    }
    path.to_str().map(str::to_owned).ok_or(Error::CodexCaFile)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// T1: `CODEX_HOME` is the configured home itself, never the API-key
    /// sibling, and is where connection tokens are looked for.
    #[test]
    fn codex_env_points_codex_home_at_the_configured_home() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("codex-home");
        let mut config = CodexConfig::default();
        assert_eq!(codex_env(&config), Ok(Vec::new()));
        config.home = Some(home.clone());
        assert_eq!(
            codex_env(&config),
            Ok(vec![(CODEX_HOME, home.clone().into_os_string())])
        );
        config.home = Some(root.path().join("absent/codex-home"));
        assert_eq!(codex_env(&config), Ok(Vec::new()));
    }
}
