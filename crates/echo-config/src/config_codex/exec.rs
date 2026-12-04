//! `[codex.exec]`: the one switch for Codex's shell and file tools (B2, ADR 0049).
//! Absent, or with `enabled = false`, the delegated thread keeps no environment
//! and the exec role never starts. An update adds the table to an installed
//! configuration that has none; `enabled = false` is how an owner keeps it off.

use crate::{BridgeConfig, ConfigError};
use std::{net::SocketAddr, path::PathBuf};

/// The loopback exec-server the `echo-bridge exec` role serves and the core connects to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexExec {
    /// A loopback address with a nonzero port.
    pub listen: SocketAddr,
    /// The capability token the core presents; the exec role sees only its SHA-256.
    pub token_file: PathBuf,
    /// The tools' working directory, the only tree the exec uid owns.
    pub workspace: PathBuf,
}

pub(crate) fn validate(config: &BridgeConfig) -> Result<(), ConfigError> {
    let Some(exec) = &config.codex.exec else {
        return Ok(());
    };
    if !exec.listen.ip().is_loopback() || exec.listen.port() == 0 {
        return Err(ConfigError::new(
            "codex.exec.listen",
            "expected a loopback address with a nonzero port",
        ));
    }
    for (field, path) in [
        ("codex.exec.token_file", &exec.token_file),
        ("codex.exec.workspace", &exec.workspace),
    ] {
        if !path.is_absolute() || path.to_str().is_none() {
            return Err(ConfigError::new(field, "expected nonempty absolute path"));
        }
    }
    if config.home.is_none() || config.codex.home.is_none() {
        return Err(ConfigError::new(
            "codex.exec",
            "requires the Codex client runner and home.dir",
        ));
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../../../../examples/bridge.example.toml");
    const HOME: &str = "[home]\ndir = '/absent/home'\n";
    const RUNNER: &str = "home = '/absent/codex-home'\n";
    const LISTEN: &str = "listen = '127.0.0.1:16910'";
    const TOKEN: &str = "token_file = '/absent/private/exec-token.txt'";
    const WORKSPACE: &str = "workspace = '/absent/home/workspace'";

    fn load(home: &str, codex: &str) -> Result<BridgeConfig, ConfigError> {
        BridgeConfig::from_toml_str(&format!("{EXAMPLE}\n{home}\n[codex]\n{codex}\n"))
    }

    fn exec(listen: &str, token: &str, workspace: &str) -> String {
        format!("{RUNNER}[codex.exec]\n{listen}\n{token}\n{workspace}")
    }

    #[test]
    fn exec_is_off_by_default_and_decodes_every_field_when_set() {
        assert_eq!(load(HOME, RUNNER).unwrap().codex.exec, None);
        let on = load(HOME, &exec(LISTEN, TOKEN, WORKSPACE)).unwrap();
        assert_eq!(
            on.codex.exec,
            Some(CodexExec {
                listen: "127.0.0.1:16910".parse().unwrap(),
                token_file: PathBuf::from("/absent/private/exec-token.txt"),
                workspace: PathBuf::from("/absent/home/workspace"),
            })
        );
        let explicit = load(HOME, &exec("enabled = true", &format!("{LISTEN}\n{TOKEN}"), WORKSPACE)).unwrap();
        assert_eq!(explicit.codex.exec, on.codex.exec);
    }

    #[test]
    fn exec_enabled_false_turns_the_tools_off_with_or_without_paths() {
        for codex in [
            format!("{RUNNER}[codex.exec]\nenabled = false"),
            exec("enabled = false", &format!("{LISTEN}\n{TOKEN}"), WORKSPACE),
        ] {
            assert_eq!(load(HOME, &codex).unwrap().codex.exec, None, "{codex}");
        }
        for (codex, expected) in [
            (
                format!("{RUNNER}[codex.exec]\nenabled = 'no'"),
                "codex.exec.enabled: invalid type or value",
            ),
            (
                format!("{RUNNER}[codex.exec]\nenabled = false\nextra = 1"),
                "codex.exec: unknown field",
            ),
        ] {
            assert_eq!(load(HOME, &codex).unwrap_err().to_string(), expected);
        }
    }

    #[test]
    fn exec_rejects_wide_listeners_relative_paths_and_a_missing_runner() {
        let listen = "codex.exec.listen: expected a loopback address with a nonzero port";
        let runner = "codex.exec: requires the Codex client runner and home.dir";
        for (home, codex, expected) in [
            (HOME, exec("listen = '0.0.0.0:16910'", TOKEN, WORKSPACE), listen), // lint-rules: allow-literal configuration parser rejection fixture
            (HOME, exec("listen = '127.0.0.1:0'", TOKEN, WORKSPACE), listen),
            (
                HOME,
                exec(LISTEN, "token_file = 'relative'", WORKSPACE),
                "codex.exec.token_file: expected nonempty absolute path",
            ),
            (
                HOME,
                exec(LISTEN, TOKEN, "workspace = ''"),
                "codex.exec.workspace: expected nonempty absolute path",
            ),
            (
                HOME,
                exec("", TOKEN, WORKSPACE),
                "codex.exec.listen: missing required field",
            ),
            (
                HOME,
                exec(LISTEN, TOKEN, "workspace = '/w'\nextra = 1"),
                "codex.exec: unknown field",
            ),
            (HOME, format!("[codex.exec]\n{LISTEN}\n{TOKEN}\n{WORKSPACE}"), runner),
            ("", exec(LISTEN, TOKEN, WORKSPACE), runner),
        ] {
            assert_eq!(load(home, &codex).unwrap_err().to_string(), expected);
        }
    }
}
