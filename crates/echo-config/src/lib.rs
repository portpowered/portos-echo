//! Synchronous bridge configuration. Base loaders read only the nominated TOML file;
//! credential paths remain literal and are never opened or expanded.

mod chatgpt_auth;
mod config_camera;
mod config_clock;
mod config_codex;
mod config_connections;
mod config_decode;
mod config_endpoint;
mod config_maps;
mod config_muse;
mod config_screen;
mod config_settings;
mod config_validate;
mod config_voice;
mod config_wakes;
pub use config_camera::{CameraConfig, vision::VisionConfig};
pub use config_clock::{ClockConfig, DEFAULT_TIME_SERVERS};
pub use config_codex::{
    CodexConfig, CodexExec, DelegateSpeed, LIVE_EMOTION_GUIDANCE, LIVE_INSTRUCTIONS, LIVE_MODEL, LIVE_SESSION_GUIDANCE,
    LIVE_VOICE, LiveProtocol, NoiseReduction, REALTIME_EFFORT, REALTIME_EMOTION_GUIDANCE, REALTIME_MODEL,
    REALTIME_VAD_THRESHOLD, REALTIME_VOICE, RUNNER_EMOTION_GUIDANCE, RUNNER_INSTRUCTIONS, RUNNER_SESSION_GUIDANCE,
    RealtimeTurn, RealtimeVad, SpeechEagerness, VadEagerness, WebSearch,
};
pub use config_connections::{
    ApprovalMode, CatalogEntry, ChatGptApp, Connection, ConnectionAuth, ConnectionSource, ConnectionsConfig,
    EntrySource, PHONE_PORT, SettingsConnection, chatgpt_apps, connection_catalog, resolve_connections,
    validate_connection_name, validate_connection_url,
};
pub use config_endpoint::{PORTOS_API_BASE, PORTOS_GATEWAY_URL, PortosEndpoint, SettingsEndpoint};
pub use config_maps::{MapsConfig, MapsKey, ROUTES_URL};
pub use config_muse::MuseConfig;
pub use config_screen::ScreenPackDownload;
pub use config_settings::{
    EffectiveConfig, SettingsLive, SettingsOptions, SettingsOverlay, SettingsScreen, SettingsServerTools,
};
pub use config_voice::VoiceConfig;
pub use config_wakes::{MotionThreshold, WakesConfig};

#[cfg(test)]
mod config_rule_tests;

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
};

/// A diagnostic containing only a field path and a fixed category, never input values.
#[derive(Debug, thiserror::Error)]
#[error("{field}: {message}")]
pub struct ConfigError {
    field: String,
    message: String,
}

impl ConfigError {
    fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
        }
    }
}

impl BridgeConfig {
    /// Parse and validate TOML without reading credentials or contacting services.
    ///
    /// # Errors
    /// Returns a safe field-specific diagnostic for invalid configuration.
    pub fn from_toml_str(input: &str) -> Result<Self, ConfigError> {
        Self::from_toml_str_with_warnings(input).map(|(config, _)| config)
    }

    /// Parse the base and return fixed diagnostics for any deprecated keys.
    ///
    /// # Errors
    /// Returns the same safe diagnostics as [`Self::from_toml_str`].
    pub fn from_toml_str_with_warnings(input: &str) -> Result<(Self, Vec<ConfigError>), ConfigError> {
        let table = toml::de::DeTable::parse(input).map_err(|error| {
            let offset = error.span().map_or(0, |span| span.start);
            ConfigError::new("config", format!("invalid TOML syntax at byte {offset}"))
        })?;
        let value = toml::de::DeValue::Table(table.into_inner());
        config_validate::reject_secrets(&value, "")?;
        let (config, warnings) = config_decode::decode(value)?;
        config_validate::validate(&config)?;
        Ok((config, warnings))
    }

    /// Read only `path`, then use the same validation as [`Self::from_toml_str`].
    /// Relative credential paths are preserved, including on repeated loads.
    ///
    /// # Errors
    /// Returns a safe config diagnostic for I/O/encoding errors, or a field error.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        Self::load_with_warnings(path).map(|(config, _)| config)
    }

    /// Read the base once and preserve its deprecation diagnostics.
    ///
    /// # Errors
    /// Returns the same safe diagnostics as [`Self::load`].
    pub fn load_with_warnings(path: impl AsRef<Path>) -> Result<(Self, Vec<ConfigError>), ConfigError> {
        let input = std::fs::read_to_string(path)
            .map_err(|_| ConfigError::new("config", "cannot read UTF-8 configuration file"))?;
        Self::from_toml_str_with_warnings(&input)
    }

    /// Check a settings overlay file against this base without applying it. The
    /// bridge's start-up fallback checks a last-known-good copy before restoring it.
    /// A missing file is the empty overlay, which is valid.
    ///
    /// # Errors
    /// The same diagnostics [`Self::load_effective`] turns into an ignored-overlay warning.
    pub fn check_overlay(&self, path: impl AsRef<Path>) -> Result<(), ConfigError> {
        let (overlay, _) = config_settings::read_overlay(path.as_ref())?;
        overlay.apply_to(self).map(|_| ())
    }

    /// The model a delegated thread starts with: the configured one
    /// ([`Self::codex_model`]), else [`DEFAULT_DELEGATE_MODEL`].
    #[must_use]
    pub fn delegate_model(&self) -> &str {
        self.codex_model().unwrap_or(DEFAULT_DELEGATE_MODEL)
    }
}

/// The delegated model when `[codex] delegate_model` and its aliases are unset.
/// Owner, 2026-12-05: gpt-6.2-sol at the ultrafast tier. The embedded Codex
/// source drops `literature_search_query` from a direct `web.run` declaration
/// (`third_party/codex/patches/0004`); with that field the backend refuses the
/// Echo's only search path (HTTP 400 "web.run is reserved").
pub const DEFAULT_DELEGATE_MODEL: &str = "gpt-6.2-sol";

/// A fully validated result from a loader. Public fields may subsequently be mutated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeConfig {
    pub home: Option<HomeConfig>,
    pub wake_earcon: bool,
    pub codex: CodexConfig,
    pub echo: EchoConfig,
    pub live: LiveConfig,
    pub voice: VoiceConfig,
    pub wakes: WakesConfig,
    pub audio: AudioConfig,
    pub clock: ClockConfig,
    pub agent: AgentConfig,
    pub muse: Option<MuseConfig>,
    pub mcp: McpConfig,
    pub portos_endpoint: PortosEndpoint,
    pub camera: CameraConfig,
    pub vision: VisionConfig,
    pub screen: ScreenConfig,
    /// Google Maps for the screen's `Map` and the runner's `maps_route`.
    pub maps: MapsConfig,
    pub audit: AuditConfig,
    pub trace: TraceConfig,
    /// Connection sign-in ports and timeout; the list itself is in the overlay.
    pub connections: ConnectionsConfig,
}

/// Private trace policy, applied when the bridge starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceConfig {
    pub payloads: bool,
    pub max_file_bytes: u64,
}

const MIB: u64 = 1024 * 1024;

impl Default for TraceConfig {
    fn default() -> Self {
        Self {
            payloads: true,
            max_file_bytes: 16 * MIB,
        }
    }
}

/// Operator-owned non-secret agent home; settings.toml is reserved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeConfig {
    pub dir: PathBuf,
    pub agent_tools: AgentTools,
}

/// Independently selected bridge-local tool groups. A missing home remains inert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentTools {
    /// No-op since the notes tools retired (B6): still parsed, saved and shown
    /// to the screen contract so installed configs keep loading, but it selects
    /// no tools. Codex's file tools edit `home/workspace/notes` instead.
    pub notes: bool,
    pub prompts: bool,
}

impl Default for AgentTools {
    fn default() -> Self {
        Self {
            notes: true,
            prompts: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EchoConfig {
    pub host: String,
    pub wyoming_port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveConfig {
    pub mode: LiveMode,
    pub credential_file: PathBuf,
    pub voice: Option<String>,
    pub session_idle_seconds: u64,
    /// GPT-Live (the default), the standard Realtime API, or the public Live API.
    pub protocol: LiveProtocol,
    /// The model, voice and answering speed a `live_api` call asks for; the
    /// other protocols ignore all three.
    pub live_model: String,
    pub live_voice: String,
    pub speech_eagerness: SpeechEagerness,
    /// The model, output voice and reasoning effort a `realtime` call asks
    /// for; the other protocols ignore all three.
    pub realtime_model: String,
    pub realtime_voice: String,
    pub realtime_effort: String,
    /// A `realtime` call's turn detection and noise reduction.
    pub realtime_turn: RealtimeTurn,
}

/// Reply audio sent ahead of playback, and what a call changes on the Echo
/// while it is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioConfig {
    /// Maximum reply audio sent ahead of playback, in complete 20 ms frames.
    pub reply_lead_ms: u16,
    /// The Echo's speaker volume (0 to 100, as the endpoint's `set-volume`)
    /// while a call is open; the volume before it comes back after. `None`
    /// leaves the volume alone.
    pub call_reply_volume: Option<u8>,
    /// libasp's speaker volume index (1 to 100) while a call is open; the
    /// device's own (`state/capture`, 80) comes back after. `None` sends none.
    pub call_asp_volume_index: Option<u8>,
    /// The reply voice's pitch raise in semitones (0 to 12); 0 leaves the
    /// reply audio untouched.
    pub voice_pitch_semitones: u8,
    /// Its formant lift in percent (0 to 40).
    pub voice_formant_percent: u8,
    /// Its presence lift at 3.5 kHz in decibels (0 to 20).
    pub voice_presence_db: u8,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            reply_lead_ms: 200,
            call_reply_volume: None,
            call_asp_volume_index: None,
            voice_pitch_semitones: 0,
            voice_formant_percent: 0,
            voice_presence_db: VOICE_PRESENCE_DB,
        }
    }
}

/// The presence lift a raised voice gets unless set.
pub const VOICE_PRESENCE_DB: u8 = 17;

impl AudioConfig {
    /// The formant lift that goes with a pitch raise: 1.8% a semitone, rounded.
    #[must_use]
    pub fn voice_formant_default(semitones: u8) -> u8 {
        u8::try_from((u16::from(semitones) * 18 + 5) / 10).unwrap_or(u8::MAX)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveMode {
    Chatgpt,
    ApiKey,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentConfig {
    /// Budget for explicit, single-task Agent Loop calls.
    pub max_tool_calls: u32,
    /// Deadline for explicit, single-task Agent Loop calls.
    pub task_deadline_seconds: u64,
    pub daily_request_cap: u64,
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpConfig {
    pub server: Vec<McpServer>,
    pub state_dir: Option<PathBuf>,
    pub client_id: Option<String>,
    pub client_name: String,
    pub scopes: Vec<String>,
    pub operator_listen: SocketAddr,
}

/// The scopes enforced by Port OS MCP, in device-authorization request order.
pub const PORTOS_MCP_SCOPES: [&str; 7] = [
    "endpoint:read",
    "endpoint:write",
    "message:send",
    "group:read",
    "group:manage",
    "subscription:read",
    "subscription:write",
];

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            server: Vec::new(),
            state_dir: None,
            client_id: None,
            client_name: "Port OS Echo".into(),
            scopes: PORTOS_MCP_SCOPES.map(String::from).into(),
            operator_listen: (std::net::Ipv4Addr::LOCALHOST, 16902).into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServer {
    pub name: String,
    pub url: String,
    pub auth: McpAuth,
    pub bearer_file: Option<PathBuf>,
    pub allow_tools: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpAuth {
    None,
    PortosDeviceCode,
    BearerFile,
}

impl McpAuth {
    pub(crate) fn default_tools(self) -> Vec<String> {
        if self != Self::PortosDeviceCode {
            return Vec::new();
        }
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
            "subscription_label_edit",
        ]
        .map(String::from)
        .into()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenConfig {
    pub listen: SocketAddr,
    pub pairing_token_file: PathBuf,
    /// Verified downloads, scheduled by the screen owner outside the voice path.
    pub packs: Vec<ScreenPackDownload>,
    /// From a reply frame's hand-off to the Echo until its sound leaves the
    /// speaker: lip-sync samples are stamped this far after the hand-off.
    pub mouth_delay_ms: u16,
    /// Show the agent's speech at the bottom of the screen.
    pub captions: bool,
    pub caption_readings: CaptionReadings,
    /// How long the last caption stays after the call ends; until then it
    /// stays up until the next reply's first caption replaces it.
    pub caption_linger_ms: u32,
    /// An agent surface with no touch for this long is closed.
    pub surface_idle_seconds: u32,
    /// Show the clock and the date on the screen. Settings changes it live.
    pub clock: bool,
    /// On a GPT-Live voice, show a fitting face when her words cue one
    /// (`faces::transcript`); a realtime voice shows faces itself.
    pub faces_from_transcript: bool,
}

/// Whether Chinese, Japanese and Korean captions carry ruby readings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaptionReadings {
    Auto,
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditConfig {
    pub log_dir: PathBuf,
}
