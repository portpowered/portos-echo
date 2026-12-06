//! Checks a decoded overlay must pass after every field is read.
use super::{SettingsOverlay, SettingsServerTools};
use crate::{AgentTools, ConfigError};

impl SettingsOverlay {
    pub(super) fn validate(&self) -> Result<(), ConfigError> {
        if let Some(value) = self.screen_pack() {
            crate::config_screen::selection(value)?;
        }
        if let Some(name) = &self.endpoint.device_name {
            crate::config_endpoint::validate_name(name)?;
        }
        if let Some(value) = self.daily_cap {
            i64::try_from(value).map_err(|_| ConfigError::new("agent.daily_request_cap", "must fit a TOML integer"))?;
        }
        // The Port OS name is checked again against the base in `apply_to`.
        crate::resolve_connections(self, None)?;
        Ok(())
    }
}

pub(super) fn single_server(
    servers: Option<Vec<SettingsServerTools>>,
) -> Result<Option<SettingsServerTools>, ConfigError> {
    let Some(mut servers) = servers else { return Ok(None) };
    if servers.len() != 1 {
        return Err(ConfigError::new("mcp.server", "expected one Port OS server override"));
    }
    Ok(servers.pop())
}

pub(super) fn home_tools(groups: &[String]) -> Result<AgentTools, ConfigError> {
    let mut tools = AgentTools {
        notes: false,
        prompts: false,
    };
    for group in groups {
        let enabled = match group.as_str() {
            "notes" => &mut tools.notes,
            "prompts" => &mut tools.prompts,
            _ => return Err(ConfigError::new("home.agent_tools", "unsupported group")),
        };
        if std::mem::replace(enabled, true) {
            return Err(ConfigError::new("home.agent_tools", "duplicate group"));
        }
    }
    Ok(tools)
}
