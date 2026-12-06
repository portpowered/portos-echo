//! Offline startup validation for the configured voice owner; no credential is read here.
use crate::{Error, bridge_voice::RunnerSkills};
use echo_wyoming::Endpoint;
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs},
    path::PathBuf,
};

pub struct Settings {
    pub config: Option<echo_config::BridgeConfig>,
    pub startup: Option<Box<echo_config::EffectiveConfig>>,
    pub runner_skills: RunnerSkills,
    pub settings_warning: Option<String>,
    pub sim_clock: bool,
    pub sim_epoch: Option<u64>,
    pub wyoming: Endpoint,
    pub live_url: String,
    pub model_url: Option<String>,
    pub trace: PathBuf,
    pub health: SocketAddr,
}

/// # Errors
/// Rejects hostnames/nonloopback inputs before any dial.
pub fn loopback(text: &str, ephemeral: bool) -> Result<SocketAddr, Error> {
    let address: SocketAddr = text.parse().map_err(|_| Error::Input)?;
    if address.ip() != Ipv4Addr::LOCALHOST || (!ephemeral && address.port() == 0) {
        return Err(Error::Input);
    }
    Ok(address)
}

/// No URL parser dependency: factory validates the origin again before use.
/// # Errors
/// Admits only a plain loopback fake origin with a nonzero numeric port.
pub fn lab_origin(text: &str) -> Result<String, Error> {
    let address = text.strip_prefix("http://").ok_or(Error::Input)?;
    let address = address.strip_suffix('/').unwrap_or(address);
    loopback(address, false)?;
    Ok(text.into())
}

/// # Errors
/// Invalid argv/configuration is an offline failure, with no credential read.
pub fn parse(args: &[String]) -> Result<Option<Settings>, Error> {
    if args == ["--help"] {
        return Ok(None);
    }
    let sim_clock = args.iter().filter(|arg| *arg == "--sim-clock").count();
    if sim_clock > 1 {
        return Err(Error::Input);
    }
    let filtered: Vec<_> = args.iter().filter(|arg| *arg != "--sim-clock").cloned().collect();
    let args = &filtered;
    let mut config = None;
    let mut trace = None;
    let mut health = None;
    let mut live = None;
    let mut model = None;
    let mut epoch = None;
    let (pairs, remainder) = args.as_chunks::<2>();
    for pair in pairs {
        let target = match pair[0].as_str() {
            "--config" => &mut config,
            "--trace" => &mut trace,
            "--health-listen" => &mut health,
            "--live-loopback" => &mut live,
            "--model-loopback" => &mut model,
            "--sim-epoch" if sim_clock != 0 => &mut epoch,
            _ => return Err(Error::Input),
        };
        if target.replace(pair[1].clone()).is_some() {
            return Err(Error::Input);
        }
    }
    if !remainder.is_empty() || live.is_some() != model.is_some() || (sim_clock != 0 && live.is_none()) {
        return Err(Error::Input);
    }
    let mut settings = configured(
        config.ok_or(Error::Input)?,
        trace.ok_or(Error::Input)?,
        health.as_deref(),
        live.as_deref().zip(model.as_deref()),
    )?;
    if let Some(settings) = &mut settings {
        settings.sim_clock = sim_clock != 0;
        settings.sim_epoch = epoch.map(|value| parse_epoch(&value)).transpose()?;
    }
    Ok(settings)
}

fn configured(
    config: String,
    trace: String,
    health: Option<&str>,
    origins: Option<(&str, &str)>,
) -> Result<Option<Settings>, Error> {
    let effective = echo_config::BridgeConfig::load_effective(config).map_err(|error| prompt_config_error(&error))?;
    let config = effective.config.clone();
    let runner_skills = RunnerSkills::load(&config)?;
    let (live_url, model_url) = configured_origins(&config, origins)?;
    // Reject an unusable grant configuration offline; the voice owner opens it later.
    crate::bridge_mcp::Settings::configured(&config)?;
    let wyoming = echo_endpoint(
        echo_address(&config.echo.host, config.echo.wyoming_port)?,
        cfg!(target_os = "android"),
    )?;
    Ok(Some(Settings {
        config: Some(config),
        settings_warning: effective.warning.as_ref().map(ToString::to_string),
        startup: Some(Box::new(effective)),
        runner_skills,
        sim_clock: false,
        sim_epoch: None,
        wyoming,
        live_url,
        model_url,
        trace: trace.into(),
        health: loopback(health.unwrap_or("127.0.0.1:16901"), true)?,
    }))
}

fn echo_endpoint(address: SocketAddr, android: bool) -> Result<Endpoint, Error> {
    if android && address == SocketAddr::from((Ipv4Addr::LOCALHOST, 16700)) {
        Endpoint::unix_first(echo_device::WYOMING_SOCKET.into(), address).map_err(|_| Error::Input)
    } else {
        Ok(address.into())
    }
}

/// The Echo's Wyoming address for a configured run: the bridge on the operator's PC dials the Echo across the LAN
/// (plan sections 1-2), so any IP literal is accepted, and a name is resolved once, here. Local-fake runs stay
/// loopback-only (`configured_origins`).
///
/// # Errors
/// A zero port, or a name that does not resolve.
pub fn echo_address(host: &str, port: u16) -> Result<SocketAddr, Error> {
    if port == 0 {
        return Err(Error::Input);
    }
    let literal = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    if let Ok(ip) = literal.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, port));
    }
    (host, port)
        .to_socket_addrs()
        .map_err(|_| Error::Input)?
        .min_by_key(SocketAddr::is_ipv6)
        .ok_or(Error::Input)
}

fn configured_origins(
    config: &echo_config::BridgeConfig,
    origins: Option<(&str, &str)>,
) -> Result<(String, Option<String>), Error> {
    let Some((live, model)) = origins else {
        let base = match config.live.mode {
            echo_config::LiveMode::Chatgpt => "https://chatgpt.com",
            echo_config::LiveMode::ApiKey => "https://api.openai.com",
        };
        return Ok((base.into(), None));
    };
    // Overrides must be origins, not endpoint URLs (including a trailing slash).
    for origin in [live, model] {
        crate::bridge_operator::validate_configured_origin(origin, &config.codex)?;
    }
    loopback(&format!("{}:{}", config.echo.host, config.echo.wyoming_port), false)?;
    loopback(&config.screen.listen.to_string(), true)?;
    for server in &config.mcp.server {
        loopback_endpoint(&server.url, server.auth == echo_config::McpAuth::PortosDeviceCode)?;
    }
    Ok((live.into(), Some(model.into())))
}

fn loopback_endpoint(url: &str, portos: bool) -> Result<(), Error> {
    let plain = url.strip_prefix("http://");
    let rest = plain
        .or(url.strip_prefix("https://").filter(|_| portos))
        .ok_or(Error::Input)?;
    loopback(rest.split('/').next().ok_or(Error::Input)?, false).map(|_| ())
}

fn parse_epoch(value: &str) -> Result<u64, Error> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(Error::Input);
    }
    value.parse().map_err(|_| Error::Input)
}

fn prompt_config_error(error: &echo_config::ConfigError) -> Error {
    let text = error.to_string();
    if [
        "home:",
        "home.dir:",
        "codex.instructions:",
        "codex.live_instructions:",
        "codex.web_search:",
        "codex.skills:",
        "codex.skills[",
        "agent.backend: removed;",
    ]
    .iter()
    .any(|prefix| text.starts_with(prefix))
    {
        Error::PromptConfig(text)
    } else {
        Error::Input
    }
}

#[cfg(test)]
#[path = "bridge_input/stored_voice_tests.rs"]
mod stored_voice_tests;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_policy_selects_only_the_android_loopback_profile() {
        let local: SocketAddr = "127.0.0.1:16700".parse().unwrap();
        let remote = SocketAddr::from(([192, 0, 2, 1], 16700));
        let alternate: SocketAddr = "127.0.0.1:16701".parse().unwrap();
        let ipv6: SocketAddr = "[::1]:16700".parse().unwrap();
        assert_eq!(
            echo_endpoint(local, true).unwrap(),
            Endpoint::unix_first(echo_device::WYOMING_SOCKET.into(), local).unwrap()
        );
        for (address, android) in [(local, false), (remote, true), (alternate, true), (ipv6, true)] {
            assert_eq!(echo_endpoint(address, android).unwrap(), address.into());
        }
    }

    #[test]
    fn settings_overlay_configured_admission_uses_values_and_preserves_base() {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().join("agent-home");
        std::fs::create_dir(&home).unwrap();
        let path = directory.path().join("bridge.toml");
        let base = format!(
            "{}\n[home]\ndir='{}'\n",
            include_str!("../../../examples/bridge.example.toml").replace("echo.example.invalid", "127.0.0.1"),
            home.display()
        );
        std::fs::write(&path, &base).unwrap();
        let settings = home.join("settings.toml");
        std::fs::write(&settings, "[voice]\nsession_listen_enabled=false\nsession_listen_seconds=42\n[agent]\ndaily_request_cap=0\nmax_tool_calls=3\n").unwrap();
        let loaded = configured(path.to_str().unwrap().into(), "unused-trace".into(), None, None)
            .unwrap()
            .unwrap();
        let config = loaded.config.unwrap();
        assert_eq!(config.voice.session_listen_seconds, 42);
        assert!(!config.voice.session_listen_enabled);
        assert_eq!(config.agent.daily_request_cap, 0);
        assert_eq!(loaded.startup.as_ref().unwrap().overlay.legacy_tool_cap(), Some(3));
        assert_eq!(loaded.settings_warning, None);
        std::fs::write(
            &settings,
            "[voice]\nsession_listen_seconds=42\n[agent]\nmax_tool_calls=0\n",
        )
        .unwrap();
        let loaded = configured(path.to_str().unwrap().into(), "unused-trace".into(), None, None)
            .unwrap()
            .unwrap();
        let config = loaded.config.unwrap();
        assert_eq!(config.voice.session_listen_seconds, 15);
        assert_eq!(config.agent.max_tool_calls, 8);
        assert_eq!(
            loaded.settings_warning.as_deref(),
            Some("settings.toml: ignored overlay: agent.max_tool_calls: must be within 1..=32")
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), base);
        assert!(!directory.path().join("unused-trace").exists());
    }

    #[test]
    fn canonical_local_routes_admit_only_loopback_dial_targets() {
        let mut config = echo_config::BridgeConfig::load(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/bridge.example.toml"),
        )
        .unwrap();
        config.echo.host = "127.0.0.1".into();
        config.screen.listen = "127.0.0.1:0".parse().unwrap();
        config.mcp.server.clear();
        let origins = Some(("http://127.0.0.1:1", "http://127.0.0.1:2"));
        config.codex.home = Some(std::env::temp_dir().join("unused-codex-home"));
        assert_eq!(
            configured_origins(&config, origins),
            Ok(("http://127.0.0.1:1".into(), Some("http://127.0.0.1:2".into())))
        );
        config.echo.host = "non-loopback.invalid".into();
        assert_eq!(configured_origins(&config, origins), Err(Error::Input));
    }
}
