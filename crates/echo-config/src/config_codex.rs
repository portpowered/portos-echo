use crate::{BridgeConfig, ConfigError, config_decode::Fields};
use std::path::PathBuf;
use toml::de::DeValue;

mod delegate_speed;
mod exec;
mod live_api;
mod live_protocol;
mod prompts;
mod realtime_turn;
pub use delegate_speed::DelegateSpeed;
pub use exec::CodexExec;
pub(crate) use exec::validate as validate_exec;
pub use live_api::{LIVE_MODEL, LIVE_VOICE, SpeechEagerness};
pub(crate) use live_protocol::validate as validate_live_protocol;
pub use live_protocol::{LiveProtocol, REALTIME_EFFORT, REALTIME_MODEL, REALTIME_VOICE};
pub use prompts::{
    LIVE_EMOTION_GUIDANCE, LIVE_INSTRUCTIONS, LIVE_SESSION_GUIDANCE, REALTIME_EMOTION_GUIDANCE,
    RUNNER_EMOTION_GUIDANCE, RUNNER_INSTRUCTIONS, RUNNER_SESSION_GUIDANCE,
};
pub(crate) use realtime_turn::realtime_turn;
pub use realtime_turn::{NoiseReduction, REALTIME_VAD_THRESHOLD, RealtimeTurn, RealtimeVad, VadEagerness};

/// Hosted read-only search modes admitted by the bridge at the pinned server.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WebSearch {
    #[default]
    Live,
    Cached,
    Disabled,
}

impl WebSearch {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Cached => "cached",
            Self::Disabled => "disabled",
        }
    }
}

/// Offline settings for the app server. Runtime admission requires `home`;
/// parsing never expands paths or reads credentials.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CodexConfig {
    pub home: Option<PathBuf>,
    /// A PEM bundle admitted before embedded Codex starts.
    pub ca_file: Option<PathBuf>,
    pub model: Option<String>,
    pub delegate_model: Option<String>,
    pub delegate_effort: Option<String>,
    /// `delegate_speed`, or the legacy `delegate_fast` boolean when it is absent.
    pub delegate_speed: DelegateSpeed,
    pub time_zone: Option<String>,
    pub web_search: WebSearch,
    pub skills: Vec<String>,
    /// Codex's shell and file tools through the exec role; `None` keeps them off.
    pub exec: Option<CodexExec>,
    /// The Codex Cloud voice tools (design 2026-12-02-cloud-workers.md); off by default.
    pub cloud_tasks: bool,
}

/// Owner, 2026-12-04: "use the voice from chatGPT". The app server no longer
/// takes a per-call voice; the `ChatGPT` backend speaks with the account's saved
/// one. An old `codex.voice` still loads, of any type, and is reported once.
pub(crate) const VOICE_IGNORED: &str = "ignored; the ChatGPT account's voice applies";

impl BridgeConfig {
    /// The delegated thread's model; the realtime model stays owned by the app server.
    #[must_use]
    pub fn codex_model(&self) -> Option<&str> {
        self.codex
            .delegate_model
            .as_deref()
            .or(self.codex.model.as_deref())
            .or(self.agent.model.as_deref())
    }
}

pub(super) fn decode(value: DeValue<'_>, warnings: &mut Vec<ConfigError>) -> Result<CodexConfig, ConfigError> {
    let mut fields = Fields::new(value, "codex")?;
    if fields.discard("voice") {
        warnings.push(ConfigError::new("codex.voice", VOICE_IGNORED));
    }
    fields.reject("instructions", "removed; use <home>/prompts/runner.md")?;
    fields.reject("live_instructions", "removed; use <home>/prompts/voice.md")?;
    let launch: Option<String> = fields.compatibility_value("launch")?;
    let binary: Option<String> = fields.compatibility_value("binary")?;
    for (key, present) in [("codex.launch", launch.is_some()), ("codex.binary", binary.is_some())] {
        if present {
            warnings.push(ConfigError::new(key, "deprecated and ignored"));
        }
    }
    let mut exec = None;
    if let Some(mut table) = fields.section("exec")? {
        // `enabled = false` keeps the tools off, and keeps the installer from adding the table again.
        if table.optional("enabled")?.unwrap_or(true) {
            exec = Some(CodexExec {
                listen: table.required("listen")?,
                token_file: table.required("token_file")?,
                workspace: table.required("workspace")?,
            });
        } else {
            table.discard("listen");
            table.discard("token_file");
            table.discard("workspace");
        }
        table.finish()?;
    }
    let config = CodexConfig {
        home: fields.optional("home")?,
        ca_file: fields.optional("ca_file")?,
        model: fields.optional("model")?,
        delegate_model: fields.optional("delegate_model")?,
        delegate_effort: fields.optional("delegate_effort")?,
        delegate_speed: DelegateSpeed::resolve(fields.optional("delegate_speed")?, fields.optional("delegate_fast")?)?
            .unwrap_or_default(),
        time_zone: fields.optional("time_zone")?,
        web_search: fields.optional("web_search")?.unwrap_or_default(),
        skills: fields.optional("skills")?.unwrap_or_default(),
        exec,
        cloud_tasks: fields.optional("cloud_tasks")?.unwrap_or_default(),
    };
    fields.finish()?;
    Ok(config)
}

impl BridgeConfig {
    /// Validate the selection before the runtime uses any name as a path component.
    /// Parsing does not inspect which skills are installed.
    ///
    /// # Errors
    /// Requires the configured client runner and agent home for a nonempty selection.
    /// Names must be distinct, single path components.
    pub fn validate_skill_selection(&self) -> Result<(), ConfigError> {
        if self.codex.skills.is_empty() {
            return Ok(());
        }
        if self.codex.home.is_none() || self.home.is_none() {
            return Err(ConfigError::new(
                "codex.skills",
                "requires the Codex client runner and home.dir",
            ));
        }
        let mut seen = std::collections::HashSet::new();
        for (index, name) in self.codex.skills.iter().enumerate() {
            let reason = if name.trim().is_empty()
                || name == "."
                || name.contains("..")
                || name.contains(['/', '\\', '\u{2028}', '\u{2029}'])
                || name.chars().any(char::is_control)
            {
                "expected a single skill name"
            } else if !seen.insert(name) {
                "duplicate skill name"
            } else {
                continue;
            };
            return Err(ConfigError::new(format!("codex.skills[{index}]"), reason));
        }
        Ok(())
    }
}

/// `live.voice` is read by nothing since the legacy direct Live owner was deleted;
/// its shape is still checked offline so existing files keep loading the same way.
pub(super) fn validate_voice(config: &BridgeConfig) -> Result<(), ConfigError> {
    if let Some(voice) = &config.live.voice
        && !voice.trim().is_empty()
        && !(voice.len() <= 32 && voice.bytes().all(|byte| byte.is_ascii_lowercase()))
    {
        return Err(ConfigError::new(
            "live.voice",
            "expected default or a realtime voice name",
        ));
    }
    Ok(())
}

/// A named `live.voice` beside a Codex home was the Codex call's fallback voice.
pub(super) fn ignored_live_voice(config: &BridgeConfig, warnings: &mut Vec<ConfigError>) {
    if config.codex.home.is_some() && config.live.voice.as_deref().is_some_and(|voice| voice != "default") {
        warnings.push(ConfigError::new("live.voice", VOICE_IGNORED));
    }
}

pub(super) fn validate(config: &CodexConfig) -> Result<(), ConfigError> {
    for (field, path) in [("codex.home", &config.home), ("codex.ca_file", &config.ca_file)] {
        if path.as_ref().is_some_and(|path| !path.is_absolute()) {
            return Err(ConfigError::new(field, "expected nonempty absolute path"));
        }
    }
    for (field, value) in [
        ("codex.model", config.model.as_deref()),
        ("codex.delegate_model", config.delegate_model.as_deref()),
    ] {
        if value.is_some_and(|value| value.trim().is_empty()) {
            return Err(ConfigError::new(field, "must be nonblank"));
        }
    }
    if config.delegate_effort.as_ref().is_some_and(String::is_empty) {
        return Err(ConfigError::new("codex.delegate_effort", "must be nonempty"));
    }
    if let Some(zone) = &config.time_zone
        && !zone.split('/').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_+-".contains(&byte))
        })
    {
        return Err(ConfigError::new("codex.time_zone", "expected IANA-name syntax"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../../../examples/bridge.example.toml");

    #[test]
    fn web_search_modes_default_live_round_trip_and_reject_input_safely() {
        let load = |fields: &str| BridgeConfig::from_toml_str(&format!("{EXAMPLE}\n[codex]\n{fields}"));
        assert_eq!(
            BridgeConfig::from_toml_str(EXAMPLE).unwrap().codex.web_search,
            WebSearch::Live
        );
        assert_eq!(load("").unwrap().codex.web_search, WebSearch::Live);
        for mode in [WebSearch::Live, WebSearch::Cached, WebSearch::Disabled] {
            let encoded = toml::to_string(&std::collections::BTreeMap::from([("web_search", mode)])).unwrap();
            assert_eq!(load(&encoded).unwrap().codex.web_search, mode);
            assert_eq!(
                load(&format!("web_search = '{}'", mode.as_str()))
                    .unwrap()
                    .codex
                    .web_search,
                mode
            );
        }
        for value in ["'unknown'", "''", "'Live'", "'indexed'", "true", "7", "[]", "{}"] {
            assert_eq!(
                load(&format!("web_search = {value}")).unwrap_err().to_string(),
                "codex.web_search: invalid type or value"
            );
        }
        assert_eq!(
            BridgeConfig::from_toml_str(include_str!("../../../examples/bridge.echo.toml"))
                .unwrap()
                .codex
                .web_search,
            WebSearch::Live
        );
    }

    #[test]
    fn cloud_tasks_default_off_and_take_only_a_boolean() {
        let load = |fields: &str| {
            BridgeConfig::from_toml_str(&format!(
                "{EXAMPLE}
[codex]
{fields}"
            ))
        };
        assert!(!load("").unwrap().codex.cloud_tasks);
        assert!(load("cloud_tasks = true").unwrap().codex.cloud_tasks);
        assert_eq!(
            load("cloud_tasks = 'yes'").unwrap_err().to_string(),
            "codex.cloud_tasks: invalid type or value"
        );
    }

    #[test]
    fn retired_launch_keys_are_ignored_and_warn_independently() {
        let load = |codex: &str| BridgeConfig::from_toml_str_with_warnings(&format!("{EXAMPLE}\n[codex]\n{codex}\n"));
        let (config, no_warnings) = load("").unwrap();
        assert!(no_warnings.is_empty());
        let launch = "codex.launch: deprecated and ignored";
        let binary = "codex.binary: deprecated and ignored";
        for (input, expected) in [
            ("launch = 'standalone'", vec![launch]),
            ("binary = 'relative or absent'", vec![binary]),
            (
                "launch = 'arbitrary'\nbinary = '/absent/app-server'",
                vec![launch, binary],
            ),
        ] {
            let (parsed, warnings) = load(input).unwrap();
            assert_eq!(parsed, config);
            assert_eq!(warnings.iter().map(ToString::to_string).collect::<Vec<_>>(), expected);
        }
        for field in ["launch", "binary"] {
            let error = load(&format!("{field} = true")).unwrap_err();
            assert_eq!(error.to_string(), format!("codex.{field}: invalid type or value"));
            assert!(load(&format!("{field} = 'one'\n{field} = 'two'")).is_err());
        }
    }

    #[test]
    fn ca_file_defaults_off_and_is_validated_offline() {
        let load = |codex: &str| BridgeConfig::from_toml_str(&format!("{EXAMPLE}\n[codex]\n{codex}\n"));
        assert_eq!(load("").unwrap().codex.ca_file, None);
        assert_eq!(
            load("ca_file = '/absent/ca.pem'").unwrap().codex.ca_file,
            Some(PathBuf::from("/absent/ca.pem"))
        );
        for (input, expected) in [
            (
                "ca_file = 'relative/ca.pem'",
                "codex.ca_file: expected nonempty absolute path",
            ),
            ("ca_file = ''", "codex.ca_file: expected nonempty absolute path"),
            ("ca_file = 7", "codex.ca_file: invalid type or value"),
        ] {
            assert_eq!(load(input).unwrap_err().to_string(), expected);
        }
    }

    #[test]
    fn echo_example_enables_portos_device_code_with_private_state() {
        let config = BridgeConfig::from_toml_str(include_str!("../../../examples/bridge.echo.toml")).unwrap();
        assert_eq!(config.mcp.operator_listen, "127.0.0.1:16902".parse().unwrap());
        assert_eq!(config.mcp.server.len(), 1);
        let server = &config.mcp.server[0];
        assert_eq!(server.name, "portos");
        assert_eq!(server.url, "https://api.portoperatingsystem.com/mcp"); // lint-rules: allow-literal offline example assertion, never contacted
        assert_eq!(server.auth, crate::McpAuth::PortosDeviceCode);
        assert_eq!(server.bearer_file, None);
        assert_eq!(
            server.allow_tools,
            [
                "control",
                "endpoint_query",
                "endpoint_show",
                "endpoint_manage",
                "group_query",
                "group_manage",
                "guide",
                "subscription_list",
                "subscription_inspect",
                "subscription_cancel",
                "subscription_label_edit"
            ]
        );
        assert_eq!(
            config.mcp.scopes,
            [
                "endpoint:read",
                "endpoint:write",
                "message:send",
                "group:read",
                "group:manage",
                "subscription:read",
                "subscription:write"
            ]
        );
        assert_eq!(
            config.mcp.state_dir,
            Some(PathBuf::from("/data/local/echo-bridge/private/portos"))
        );
    }

    #[test]
    fn echo_example_is_a_private_install_with_loopback_listeners() {
        let config = BridgeConfig::from_toml_str(include_str!("../../../examples/bridge.echo.toml")).unwrap();
        assert_eq!(
            (config.echo.host.as_str(), config.echo.wyoming_port),
            ("127.0.0.1", 16700)
        );
        assert_eq!(config.screen.listen, "127.0.0.1:16900".parse().unwrap());
        assert_eq!(config.live.mode, crate::LiveMode::Chatgpt);
        let private = std::path::Path::new("/data/local/echo-bridge/private");
        for path in [
            config.codex.home.as_deref(),
            Some(config.live.credential_file.as_path()),
            Some(config.screen.pairing_token_file.as_path()),
            Some(config.audit.log_dir.as_path()),
        ] {
            assert_eq!(path.and_then(std::path::Path::parent), Some(private));
        }
        assert_eq!(
            config.codex.ca_file,
            Some(PathBuf::from("/data/local/echo-bridge/cacert.pem"))
        );
    }

    #[test]
    fn agent_home_unchanged_builtin_runner_default() {
        assert!(RUNNER_INSTRUCTIONS.starts_with("Client audio bridge\n\nFor Port OS device control,"));
    }

    #[test]
    fn agent_home_removed_prompts_name_files_without_echoing_values() {
        for (key, file) in [("instructions", "runner"), ("live_instructions", "voice")] {
            for value in ["'discarded prompt'", "false", "''", "{ nested = 1 }"] {
                let input = format!("{EXAMPLE}\n[codex]\n{key} = {value}\n");
                assert_eq!(
                    BridgeConfig::from_toml_str(&input).unwrap_err().to_string(),
                    format!("codex.{key}: removed; use <home>/prompts/{file}.md")
                );
            }
        }
    }

    #[test]
    fn agent_home_is_optional_absolute_offline_and_sanitized() {
        assert_eq!(BridgeConfig::from_toml_str(EXAMPLE).unwrap().home, None);
        for (fields, expected) in [
            ("", "home.dir: missing required field"),
            ("dir=''", "home.dir: expected nonempty absolute path"),
            ("dir='relative'", "home.dir: expected nonempty absolute path"),
            ("dir='~/home'", "home.dir: expected nonempty absolute path"),
            ("dir=false", "home.dir: invalid type or value"),
            ("dir='/unused'\nunknown='discarded'", "home: unknown field"),
            (
                "dir='/unused'\npassword='discarded'",
                "home.password: secrets go in files, not config",
            ),
            (
                "dir='/unused'\nunknown={token='discarded'}",
                "home.token: secrets go in files, not config",
            ),
        ] {
            assert_eq!(
                BridgeConfig::from_toml_str(&format!("{EXAMPLE}\n[home]\n{fields}"))
                    .unwrap_err()
                    .to_string(),
                expected
            );
        }
    }
}
