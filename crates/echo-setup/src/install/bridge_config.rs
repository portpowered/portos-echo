//! The one reader of a `bridge.toml`, local or installed. It parses the text once and
//! projects only what setup needs: `[live]`'s mode and credential path, `[screen]`'s
//! loopback port and `[connections]`'s callback port. Referenced files are never opened.
//!
//! It is deliberately not echo-config's loader. That loader validates paths with the host's
//! `Path::is_absolute`, so an Android path such as `codex.home` fails on Windows, and it
//! refuses keys newer than this setup build, while setup must read any installed bridge's
//! config on Windows and Linux. Each projection fails as `setup_config_invalid`.
use super::api_key::AuthMode;
use crate::{Failure, Result};
use serde::Deserialize;

const INVALID: Failure = Failure("setup_config_invalid");

/// Parsed config text. Deliberately implements neither `Debug` nor `Display`.
pub(crate) struct BridgeConfig(toml::Table);

#[derive(Deserialize, Default)]
struct Live {
    mode: Option<String>,
    credential_file: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Screen {
    #[serde(default = "default_listen")]
    listen: std::net::SocketAddr,
    pairing_token_file: String,
    // The bridge owns optional screen packs. Setup only needs the local listener and pairing path.
    #[serde(rename = "packs", default)]
    _packs: serde::de::IgnoredAny,
    // Lip-sync timing is the bridge's too.
    #[serde(rename = "mouth_delay_ms", default)]
    _mouth_delay_ms: serde::de::IgnoredAny,
}

#[derive(Deserialize, Default)]
struct Connections {
    codex_callback_port: Option<u16>,
}

fn default_listen() -> std::net::SocketAddr {
    (std::net::Ipv4Addr::UNSPECIFIED, 16900).into()
}

impl BridgeConfig {
    /// # Errors
    /// `setup_config_invalid` for malformed TOML.
    pub(crate) fn parse(raw: &str) -> Result<Self> {
        toml::from_str(raw).map(Self).map_err(|_| INVALID)
    }

    /// `live.mode` (default `chatgpt`) and `live.credential_file`, never the credential.
    /// # Errors
    /// `setup_config_invalid` for a malformed `[live]` or an unknown mode.
    pub(crate) fn live(&self) -> Result<(AuthMode, Option<String>)> {
        let live = match self.0.get("live") {
            Some(value) => Live::deserialize(value.clone()).map_err(|_| INVALID)?,
            None => Live::default(),
        };
        let mode = match live.mode.as_deref() {
            None | Some("chatgpt") => AuthMode::Chatgpt,
            Some("api_key") => AuthMode::ApiKey,
            Some(_) => return Err(INVALID),
        };
        Ok((mode, live.credential_file))
    }

    /// The screen's loopback port, with the install owner's fixed pairing path.
    /// This is a screen projection, not validation of the full runtime config.
    /// # Errors
    /// `setup_config_invalid` for a missing or unknown-keyed `[screen]`, a non-loopback
    /// or zero port, or any other pairing path.
    pub(crate) fn screen_port(&self, a2: bool) -> Result<u16> {
        let value = self.0.get("screen").ok_or(INVALID)?;
        let screen = Screen::deserialize(value.clone()).map_err(|_| INVALID)?;
        let pairing = if a2 {
            "/data/local/echo/private/screen-pairing.txt"
        } else {
            "/data/local/echo-bridge/private/screen-pairing.txt"
        };
        if screen.listen.ip() != std::net::Ipv4Addr::LOCALHOST
            || screen.listen.port() == 0
            || screen.pairing_token_file != pairing
        {
            return Err(INVALID);
        }
        Ok(screen.listen.port())
    }

    /// The Echo's loopback port that a connection's sign-in returns to; the
    /// default is echo-config's.
    /// # Errors
    /// `setup_config_invalid` for a malformed `[connections]` or a reserved port.
    pub(crate) fn callback_port(&self) -> Result<u16> {
        let connections = match self.0.get("connections") {
            Some(value) => Connections::deserialize(value.clone()).map_err(|_| INVALID)?,
            None => Connections::default(),
        };
        let port = connections.codex_callback_port.unwrap_or(8766);
        if port < 1024 { Err(INVALID) } else { Ok(port) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = include_str!("../../../../examples/bridge.echo.toml");

    fn live(raw: &str) -> Result<(AuthMode, Option<String>)> {
        BridgeConfig::parse(raw)?.live()
    }

    fn screen_port(raw: &str, a2: bool) -> Result<u16> {
        BridgeConfig::parse(raw)?.screen_port(a2)
    }

    #[test]
    fn live_projects_mode_and_path_without_credentials() -> Result<()> {
        assert_eq!(
            live(BASE)?,
            (
                AuthMode::Chatgpt,
                Some("/data/local/echo-bridge/private/live.json".into())
            )
        );
        let api = BASE.replace("mode = \"chatgpt\"", "mode = \"api_key\"");
        assert_eq!(live(&api)?.0, AuthMode::ApiKey);
        assert_eq!(live("[live]\ncredential_file = 'x'\n")?.0, AuthMode::Chatgpt);
        assert_eq!(live("[echo]\n")?, (AuthMode::Chatgpt, None));
        for raw in ["[live]\nmode = 'other'\n", "[live]\nmode = 5\n", "live = 5\n", "[live"] {
            assert_eq!(live(raw), Err(INVALID), "{raw}");
        }
        Ok(())
    }

    #[test]
    fn installed_config_projects_only_loopback_screen_and_fixed_pairing() {
        assert_eq!(screen_port(BASE, false), Ok(16900));
        assert_eq!(screen_port(&BASE.replace("16900", "17300"), false), Ok(17300));
        let a2 = BASE.replace(
            "/data/local/echo-bridge/private/screen",
            "/data/local/echo/private/screen",
        );
        assert_eq!(screen_port(&a2, true), Ok(16900));
        assert_eq!(screen_port(&a2, false), Err(INVALID));
        assert_eq!(screen_port("[echo]\n", false), Err(INVALID));
        for raw in [
            BASE.replace("127.0.0.1:16900", "0.0.0.0:16900"), // lint-rules: allow-literal inert rejected config fixture
            BASE.replace("127.0.0.1:16900", "127.0.0.1:0"),
            BASE.replace("screen-pairing.txt", "codex-home/auth.json"),
            BASE.replace("screen-pairing.txt", "../private/screen-pairing.txt"),
            format!("{BASE}\nSYNTHETIC-PRIVATE-PATH"),
            BASE.replace("listen =", "token = 'SYNTHETIC-TOKEN'\nlisten ="),
        ] {
            assert_eq!(screen_port(&raw, false), Err(INVALID));
        }
    }

    #[test]
    fn each_projection_reads_only_its_own_table() -> Result<()> {
        // A [screen] key this setup build does not know leaves the live projection readable,
        // and an odd [live] leaves the screen projection readable, as with two readers.
        let config = BridgeConfig::parse(&BASE.replace("listen =", "future_key = 1\nlisten ="))?;
        assert_eq!(config.live()?.0, AuthMode::Chatgpt);
        assert_eq!(config.screen_port(false), Err(INVALID));
        let config = BridgeConfig::parse(&BASE.replace("mode = \"chatgpt\"", "mode = \"other\""))?;
        assert_eq!(config.screen_port(false), Ok(16900));
        assert_eq!(config.live(), Err(INVALID));
        assert_eq!(config.callback_port(), Ok(8766));
        for (value, port) in [("18766", Ok(18766)), ("80", Err(INVALID)), ("'x'", Err(INVALID))] {
            let raw = format!("{BASE}\n[connections]\ncodex_callback_port = {value}\n");
            let config = BridgeConfig::parse(&raw)?;
            assert_eq!((config.callback_port(), config.screen_port(false)), (port, Ok(16900)));
        }
        Ok(())
    }
}
