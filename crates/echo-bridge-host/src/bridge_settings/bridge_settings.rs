//! Serialized, fixed-target persistence for the paired screen's settings host.
//! The host owns authorization and restart admission; this owner performs no exec.
use echo_config::{BridgeConfig, ConfigError, SettingsOverlay};
use std::path::PathBuf;

#[path = "settings_host/account_voice.rs"]
pub mod account_voice;
#[path = "settings_host/openai_account.rs"]
pub mod openai_account;
#[path = "settings_host/portos_permissions.rs"]
pub mod portos_permissions;
mod settings_atomic;
mod settings_host;
pub mod settings_process;
pub mod settings_restart;
mod signin_event;
pub use settings_host::{SettingsHost, settings_v2::legacy_only};
pub use signin_event::{signin_completed, signin_scope, take_signin};

/// The Port OS endpoint warning when its connection cannot be reached.
pub const UNAVAILABLE: &str = "Port OS endpoint connection is unavailable.";

/// The Port OS grant's operator listener serves the account's sign-in status
/// and relink through this port, which the grant owns (ADR 0056).
impl echo_bridge_state::bridge_mcp::AccountRoutes for openai_account::Account {
    fn recovery_status(&self) -> serde_json::Value {
        openai_account::Account::recovery_status(self)
    }

    fn relink_start(&self) -> bool {
        openai_account::Account::relink_start(self)
    }
}

/// The warning a failed restart leaves on saved settings.
pub const RESTART_FAILED: &str = "Could not restart bridge; saved settings remain pending";

/// Safe diagnostics: no submitted prompt, setting value or filesystem path.
#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("home.dir: settings unavailable")]
    Unavailable,
    #[error("Settings change requires a bridge restart")]
    RestartUnavailable,
    #[error("{0}")]
    Validation(#[from] ConfigError),
    #[error("{0}")]
    Prompt(&'static str),
    #[error("Could not save file; previous file retained")]
    Persistence,
    #[error("File replaced but durability is uncertain; reload before saving again")]
    Durability,
}

/// The only two prompt destinations. HTTP path strings never become file paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptKind {
    Voice,
    Runner,
}

impl PromptKind {
    fn filename(self) -> &'static str {
        match self {
            Self::Voice => "voice.md",
            Self::Runner => "runner.md",
        }
    }

    fn validate(self, text: &str) -> Result<(), SettingsError> {
        let message = match (self, text.trim().is_empty(), text.len() > 32_768) {
            (Self::Voice, true, _) => Some("prompts/voice.md: empty prompt"),
            (Self::Runner, true, _) => Some("prompts/runner.md: empty prompt"),
            (Self::Voice, _, true) => Some("prompts/voice.md: prompt exceeds 32768 bytes"),
            (Self::Runner, _, true) => Some("prompts/runner.md: prompt exceeds 32768 bytes"),
            _ => None,
        };
        message.map_or(Ok(()), |message| Err(SettingsError::Prompt(message)))
    }
}

/// One mutable owner serializes sparse merges and atomic replacements.
/// `base` is the validated operator configuration, never the overlaid config.
/// The active runtime keeps its own config until a separately admitted restart.
pub struct SettingsStore {
    base: BridgeConfig,
    overlay: SettingsOverlay,
    effective: BridgeConfig,
    home: PathBuf,
    uncertain: bool,
    restart_allowed: bool,
    #[cfg(test)]
    fail_next_directory_sync: bool,
}

impl SettingsStore {
    /// Mount only a configured home and an already accepted startup overlay.
    ///
    /// # Errors
    /// Refuses absent home, invalid candidate or unavailable directory.
    pub fn open(base: BridgeConfig, overlay: SettingsOverlay) -> Result<Self, SettingsError> {
        let effective = overlay.apply_to(&base)?;
        let home = base.home.as_ref().ok_or(SettingsError::Unavailable)?.dir.clone();
        if !home.is_absolute() {
            return Err(SettingsError::Unavailable);
        }
        crate::bridge_private::directory(&home).map_err(|_| SettingsError::Unavailable)?;
        Ok(Self {
            base,
            overlay,
            effective,
            home,
            uncertain: false,
            restart_allowed: true,
            #[cfg(test)]
            fail_next_directory_sync: false,
        })
    }

    /// Last durably accepted editable values, distinct from the running config.
    #[must_use]
    pub fn effective(&self) -> &BridgeConfig {
        &self.effective
    }

    /// Merge and validate before touching disk. Returns whether runtime values
    /// changed from the last accepted save; an effective no-op needs no restart.
    ///
    /// # Errors
    /// Returns echo-config's validation error or a fixed persistence diagnostic.
    pub fn save(&mut self, patch: &SettingsOverlay) -> Result<bool, SettingsError> {
        self.save_patch(patch, false)
    }

    fn save_confirmed(&mut self, patch: &SettingsOverlay) -> Result<bool, SettingsError> {
        self.save_patch(patch, true)
    }

    fn save_patch(&mut self, patch: &SettingsOverlay, confirm: bool) -> Result<bool, SettingsError> {
        #[cfg(test)]
        if std::mem::take(&mut self.fail_next_directory_sync) {
            return self.save_with_confirmation(patch, confirm, |stage| {
                if stage == settings_atomic::Stage::DirectorySync {
                    Err(std::io::Error::other("injected sync failure"))
                } else {
                    Ok(())
                }
            });
        }
        self.save_with_confirmation(patch, confirm, |_| Ok(()))
    }

    #[cfg(test)]
    fn save_with(
        &mut self,
        patch: &SettingsOverlay,
        check: impl FnMut(settings_atomic::Stage) -> std::io::Result<()>,
    ) -> Result<bool, SettingsError> {
        self.save_with_confirmation(patch, false, check)
    }

    fn save_with_confirmation(
        &mut self,
        patch: &SettingsOverlay,
        confirm: bool,
        check: impl FnMut(settings_atomic::Stage) -> std::io::Result<()>,
    ) -> Result<bool, SettingsError> {
        if self.uncertain {
            return Err(SettingsError::Durability);
        }
        // The connection tools write the list themselves; never restore an older one.
        if let Some(stored) = self.stored_connections() {
            self.overlay = self.overlay.clone().with_connections(stored);
        }
        let candidate = self.overlay.merge(patch);
        let config = candidate.apply_to(&self.base)?;
        let changed = !same_values(&self.effective, &config);
        if changed && !self.restart_allowed {
            return Err(SettingsError::RestartUnavailable);
        }
        if candidate != self.overlay {
            let text = candidate.to_toml_string()?;
            let result = settings_atomic::replace_with_confirmation(
                &self.home,
                "settings.toml",
                text.as_bytes(),
                confirm,
                check,
            );
            self.uncertain = matches!(result, Err(SettingsError::Durability));
            result?;
            self.overlay = candidate;
            self.effective = config;
        }
        Ok(changed)
    }

    /// The list in `settings.toml` now, when it differs from the one held.
    fn stored_connections(&self) -> Option<Vec<echo_config::SettingsConnection>> {
        let text = std::fs::read_to_string(self.home.join("settings.toml")).ok()?;
        let stored = SettingsOverlay::from_toml_str(&text).ok()?;
        (stored.connections() != self.overlay.connections()).then(|| stored.connections().to_vec())
    }

    /// Remove a stored `codex.voice` from `settings.toml`, once (owner,
    /// 2026-12-04: the `ChatGPT` account's voice applies). Every other key is
    /// kept and an emptied `[codex]` is dropped. Returns whether it rewrote
    /// the file; anything the loader would refuse is left for the loader.
    fn drop_stored_voice(&mut self) -> Result<bool, SettingsError> {
        let path = self.home.join("settings.toml");
        if !std::fs::symlink_metadata(&path).is_ok_and(|file| file.is_file() && file.len() <= 65_536) {
            return Ok(false);
        }
        let parsed = std::fs::read_to_string(&path)
            .ok()
            .map(|text| text.parse::<toml::Table>());
        let Some(Ok(mut table)) = parsed else {
            return Ok(false);
        };
        let Some(toml::Value::Table(codex)) = table.get_mut("codex") else {
            return Ok(false);
        };
        if codex.remove("voice").is_none() {
            return Ok(false);
        }
        if codex.is_empty() {
            table.remove("codex");
        }
        let text = toml::to_string(&table).map_err(|_| SettingsError::Persistence)?;
        let result = settings_atomic::replace(&self.home, "settings.toml", text.as_bytes(), |_| Ok(()));
        self.uncertain = matches!(result, Err(SettingsError::Durability));
        result.map(|()| true)
    }

    /// Save exact UTF-8 bytes to a fixed prompt destination, without a restart.
    ///
    /// # Errors
    /// Refuses blank/oversized text and reports persistence failure safely.
    pub fn save_prompt(&mut self, kind: PromptKind, text: &str) -> Result<(), SettingsError> {
        kind.validate(text)?;
        let directory = self.home.join("prompts");
        crate::bridge_private::directory(&directory).map_err(|_| SettingsError::Persistence)?;
        settings_atomic::replace(&directory, kind.filename(), text.as_bytes(), |_| Ok(()))
    }
}

/// Whether two accepted configs run the same. The overlay's `connections` list
/// never reaches `BridgeConfig` (each call resolves it afresh), so a change to
/// it alone asks for no restart.
fn same_values(first: &BridgeConfig, second: &BridgeConfig) -> bool {
    first.voice.session_listen_enabled == second.voice.session_listen_enabled
        && first.voice.session_listen_seconds == second.voice.session_listen_seconds
        && first.agent.daily_request_cap == second.agent.daily_request_cap
        && first.codex.web_search == second.codex.web_search
        && first.codex_model() == second.codex_model()
        && first.codex.delegate_effort == second.codex.delegate_effort
        && first.codex.delegate_speed == second.codex.delegate_speed
        && first.home == second.home
        && first.mcp == second.mcp
        && first.muse == second.muse
        && first.screen.captions == second.screen.captions
        && first.screen.caption_readings == second.screen.caption_readings
        && first.live == second.live
        && first.vision == second.vision
}

#[cfg(test)]
mod settings_tests;

#[cfg(test)]
pub(crate) mod settings_http_tests;
