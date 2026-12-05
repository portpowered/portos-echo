//! The overlay's `[[connections]]` list: one more allowlisted key, replaced
//! whole by a patch that carries it.
use super::SettingsOverlay;
use crate::{BridgeConfig, ChatGptApp, ConfigError, Connection, McpAuth, SettingsConnection};
use std::collections::BTreeMap;

impl SettingsOverlay {
    /// The saved connections, in order; empty when none are stored.
    #[must_use]
    pub fn connections(&self) -> &[SettingsConnection] {
        self.connections.as_deref().unwrap_or_default()
    }

    /// A patch, or a candidate, whose list replaces the stored one.
    #[must_use]
    pub fn with_connections(mut self, connections: Vec<SettingsConnection>) -> Self {
        self.connections = Some(connections);
        self
    }

    /// The same overlay with no list, for comparing everything else.
    #[must_use]
    pub fn without_connections(&self) -> Self {
        Self {
            connections: None,
            ..self.clone()
        }
    }

    pub(super) fn encode_connections(&self, root: &mut BTreeMap<&str, toml::Value>) -> Result<(), ConfigError> {
        let Some(connections) = &self.connections else {
            return Ok(());
        };
        let values = connections
            .iter()
            .map(toml::Value::try_from)
            .collect::<Result<_, _>>()
            .map_err(|_| ConfigError::new("connections", "cannot encode overlay"))?;
        root.insert("connections", toml::Value::Array(values));
        Ok(())
    }
}

impl BridgeConfig {
    /// The connections saved in the home's `settings.toml`, read afresh so a
    /// saved change reaches the next call without a restart. No home, or no
    /// file, is no connections.
    ///
    /// # Errors
    /// An unreadable overlay, or a list `resolve_connections` refuses.
    pub fn saved_connections(&self) -> Result<Vec<Connection>, ConfigError> {
        let Some(home) = &self.home else {
            return Ok(Vec::new());
        };
        let (overlay, _) = super::read_overlay(&home.dir.join("settings.toml"))?;
        crate::resolve_connections(&overlay, portos_name(self))
    }

    /// The Echo's saved `ChatGPT` connector settings, read afresh like
    /// `saved_connections`.
    ///
    /// # Errors
    /// An unreadable overlay, or a list `chatgpt_apps` refuses.
    pub fn saved_chatgpt_apps(&self) -> Result<Vec<ChatGptApp>, ConfigError> {
        let Some(home) = &self.home else {
            return Ok(Vec::new());
        };
        let (overlay, _) = super::read_overlay(&home.dir.join("settings.toml"))?;
        crate::chatgpt_apps(&overlay)
    }
}

/// The active Port OS server's name, which no connection may take.
pub(super) fn portos_name(base: &BridgeConfig) -> Option<&str> {
    base.mcp
        .server
        .first()
        .filter(|server| server.auth == McpAuth::PortosDeviceCode)
        .map(|server| server.name.as_str())
}
