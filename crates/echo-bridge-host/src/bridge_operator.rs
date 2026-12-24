//! Operator commands are parsed offline, before run-only resources are created.
use crate::Error;
use echo_config::BridgeConfig;
use echo_signin::OperatorCommand;
pub mod codex_host;
pub use codex_host::{HostOptions, Launch, prepare_codex_env};
pub(crate) use codex_host::{connection_signin, screen_account};
mod codex_routes;
mod muse_import;
pub use codex_routes::LocalRoutes;
pub use codex_routes::lab_origin;
pub(crate) use codex_routes::validate_configured_origin;
pub use muse_import::ImportMuse;
use std::{io::Write, path::PathBuf};

pub const HELP: &str = "echo-bridge --config PATH --trace PATH [--health-listen 127.0.0.1:PORT] [--live-loopback ORIGIN --model-loopback ORIGIN] [--sim-clock [--sim-epoch UNIX_SECONDS]]\n\
echo-bridge signin --config PATH [--browser]\n\
echo-bridge import-codex --config PATH --path PATH\n\
echo-bridge import-muse --config PATH --path PATH\n\
echo-bridge status --config PATH\n\
echo-bridge kill --config PATH [--clear]\n\
echo-bridge link --config PATH\n\
echo-bridge --refresh-now --config PATH\n\
echo-bridge unlink --config PATH\n\
echo-bridge clock check|sync [--config PATH] [--threshold-ms N]\n\
echo-bridge state snapshot --config PATH --tag TAG\n\
echo-bridge state restore --config PATH (--tag TAG | --last-good)\n\
echo-bridge state list --config PATH\n\
echo-bridge device [args...]\n\
echo-bridge codex tools --json\n\
echo-bridge notices";

/// Write the notices for components linked into this bridge.
/// # Errors
/// Return a fixed diagnostic if the writer fails.
pub fn notices(out: &mut impl Write) -> Result<(), Error> {
    echo_device::notices(out).map_err(|_| Error::Control)?;
    echo_codex_embed::notices(out).map_err(|_| Error::Control)?;
    Ok(())
}

pub struct Command {
    config: PathBuf,
    operation: OperatorCommand,
}

/// Recognizes operator verbs without loading config, reading credentials or dialing.
/// # Errors
/// Rejects duplicate, incomplete and command-inappropriate flags.
pub fn parse(args: &[String]) -> Result<Option<Command>, Error> {
    let Some(verb) = args.first().map(String::as_str) else {
        return Ok(None);
    };
    if !["signin", "import-codex", "status", "kill"].contains(&verb) {
        return Ok(None);
    }
    let mut config = None;
    let mut path = None;
    let mut browser = false;
    let mut clear = false;
    let mut flags = args[1..].iter();
    while let Some(flag) = flags.next() {
        match flag.as_str() {
            "--config" => value(&mut config, flags.next())?,
            "--path" if verb == "import-codex" => value(&mut path, flags.next())?,
            "--browser" if verb == "signin" && !browser => browser = true,
            "--clear" if verb == "kill" && !clear => clear = true,
            _ => return Err(Error::Input),
        }
    }
    let operation = match verb {
        "signin" => OperatorCommand::Signin { browser },
        "import-codex" => OperatorCommand::ImportCodex {
            path: path.ok_or(Error::Input)?.into(),
        },
        "kill" => OperatorCommand::KillSwitch { enabled: !clear },
        _ => OperatorCommand::Status,
    };
    Ok(Some(Command {
        config: config.ok_or(Error::Input)?.into(),
        operation,
    }))
}

fn value(target: &mut Option<String>, input: Option<&String>) -> Result<(), Error> {
    let input = input.filter(|text| !text.is_empty() && !text.starts_with("--"));
    if target.replace(input.ok_or(Error::Input)?.clone()).is_some() {
        return Err(Error::Input);
    }
    Ok(())
}

pub struct Prepared {
    config: BridgeConfig,
    operation: OperatorCommand,
    warnings: Vec<echo_config::ConfigError>,
}

impl Prepared {
    /// Fixed deprecation diagnostics for this admitted configuration.
    #[must_use]
    pub fn warnings(&self) -> &[echo_config::ConfigError] {
        &self.warnings
    }

    /// The admitted configuration and the operation to run on it.
    #[must_use]
    pub fn into_parts(self) -> (BridgeConfig, OperatorCommand) {
        (self.config, self.operation)
    }

    /// Admit the configured CA and pin `CODEX_HOME` before starting an account
    /// operation's runtime.
    ///
    /// # Errors
    /// Returns a fixed diagnostic if Codex's environment cannot be prepared.
    pub fn prepare_process_env(&self) -> Result<(), Error> {
        if matches!(self.operation, OperatorCommand::Status)
            || matches!(self.operation, OperatorCommand::Signin { .. })
                && self.config.live.mode == echo_config::LiveMode::Chatgpt
        {
            prepare_codex_env(&self.config.codex)?;
        }
        Ok(())
    }
}

impl Command {
    /// Load offline configuration without touching credentials or the app-server home.
    /// # Errors
    /// Fixed categories only; unsupported import never reads its source.
    pub fn prepare(self) -> Result<Prepared, Error> {
        let (config, warnings) = BridgeConfig::load_with_warnings(&self.config).map_err(|_| Error::Input)?;
        if matches!(self.operation, OperatorCommand::ImportCodex { .. }) {
            return Err(Error::CodexImport);
        }
        if !matches!(self.operation, OperatorCommand::KillSwitch { .. }) && config.codex.home.is_none() {
            return Err(Error::CodexHomeRequired);
        }
        Ok(Prepared {
            config,
            operation: self.operation,
            warnings,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(text: &str) -> Vec<String> {
        text.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn operator_flags_select_exact_commands_without_reading_missing_paths() {
        for (text, expected) in [
            ("signin --config absent", "device"),
            ("signin --browser --config absent", "browser"),
            ("import-codex --path explicit --config absent", "import"),
            ("status --config absent", "status"),
        ] {
            let command = parse(&args(text)).unwrap().unwrap();
            assert_eq!(command.config, PathBuf::from("absent"));
            match command.operation {
                OperatorCommand::Signin { browser } => assert_eq!(expected, if browser { "browser" } else { "device" }),
                OperatorCommand::ImportCodex { path } => {
                    assert_eq!(expected, "import");
                    assert_eq!(path, PathBuf::from("explicit"));
                }
                OperatorCommand::Status => assert_eq!(expected, "status"),
                OperatorCommand::Signout | OperatorCommand::KillSwitch { .. } => unreachable!(),
            }
        }
        assert!(parse(&args("--help")).unwrap().is_none());
    }

    #[test]
    fn operator_invalid_inputs_fail_offline() {
        for text in [
            "signin",
            "signin --config",
            "signin --config --browser",
            "signin --config x --browser --browser",
            "status --config x --config y",
            "status --config x --browser",
            "status --config x --trace y",
            "import-codex --config x",
            "import-codex --config x --path y --path z",
            "signin --config x --path y",
            "kill --config x --clear --clear",
            "kill --config x --browser",
            "kill --config x --path y",
            "kill --clear",
            "status --config x --clear",
        ] {
            assert_eq!(parse(&args(text)).err(), Some(Error::Input));
        }
    }

    #[test]
    fn kill_flags_select_exact_state_without_reading_a_credential() {
        for (text, enabled) in [("kill --config absent", true), ("kill --clear --config absent", false)] {
            let command = parse(&args(text)).unwrap().unwrap();
            assert!(matches!(command.operation, OperatorCommand::KillSwitch { enabled: actual } if actual == enabled));
        }
    }
}
