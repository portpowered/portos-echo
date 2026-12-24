//! Parse all arguments before any external effect.
use crate::{Failure, Result};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::PathBuf;

pub const VERSION: &str = env!("ECHO_SETUP_RELEASE_VERSION");
pub(crate) const RELEASE_BASE: &str = "https://github.com/portpowered/portos-echo/releases/download";
pub mod output;

pub const HELP: &str = "echo-setup --help | --version
echo-setup install [--install-path a2|legacy] [--version VERSION | --from-dir DIR] [--config FILE [--force]] [--openai-api-key-file FILE] [--host-signin] [--reclaim-caches] [--untested-board] [OPTIONS]
echo-setup update [--version VERSION | --from-dir DIR] [--config FILE --force] [--openai-api-key-file FILE] [--host-signin] [OPTIONS]
echo-setup status|rollback|doctor [OPTIONS]
echo-setup uninstall [--purge] [OPTIONS]
echo-setup wifi status [WIFI OPTIONS]
echo-setup wifi join --ssid NAME [--password-file FILE] [WIFI OPTIONS]
echo-setup connection list [WIFI OPTIONS]
echo-setup connection add SERVICE [--auth oauth|own-app|key] [--client-id ID] [--no-browser] [WIFI OPTIONS]
echo-setup connection add HTTPS-ADDRESS --name NAME [--auth oauth|own-app|key] [--client-id ID] [--header HEADER] [--no-browser] [WIFI OPTIONS]
echo-setup connection key NAME [WIFI OPTIONS]
echo-setup connection app NAME --client-id ID [WIFI OPTIONS]
echo-setup connection signin NAME [--no-browser] [WIFI OPTIONS]
echo-setup connection approval NAME approve|read-only [WIFI OPTIONS]
echo-setup connection remove NAME [WIFI OPTIONS]
OPTIONS: --adb PATH --serial DEVICE --json --timeout-seconds N --release-base URL
WIFI OPTIONS: --adb PATH --serial DEVICE --json --timeout-seconds N
Default release matches this executable; never latest. Versions omit leading v.
Native releases use A2 and require a rooted Echo Show 8 or 5 (2nd gen). Verified format 1 releases default to legacy.
--force requires a readable --config FILE and replaces only the base config.
Install and update keep an installed config: they refuse a different --config FILE without --force.
--reclaim-caches removes regenerable caches after a verified bridge stop and rechecks /data.
--untested-board installs on an Echo docs/devices.md lists as untested (Echo Show 5 or 8 1st gen); never by default.
--openai-api-key-file writes the key to live.credential_file and skips ChatGPT sign-in;
the applied config must set [live] mode = api_key. The key is never printed.
A2 hands ChatGPT sign-in to the Echo screen and waits; --host-signin signs in from this PC instead.
Install stops with setup_wifi_required while the Echo cannot reach the internet; the Echo keeps running.
Downloads require HTTPS; explicit http://127.0.0.1:PORT mirrors are for local tests.
Exit 0: completed; 1: prerequisite/integrity/device failure; 2: usage; 3: setup timeout.
Expired provider codes also exit 3. Run install again to resume with a fresh code.
Ctrl+C cancels setup with exit 1 after bounded cleanup; run install again to resume. A2 leaves the Echo running,
except during sign-in, linking or the API-key check (setup_account_cancelled): it stays stopped until install.
Connection asks for a key or an app's secret without showing it, or reads one line from piped stdin.
There is no argument, variable or file for it. Connection signin opens a page on this PC; --no-browser only prints it.
Only connection and wifi join without --password-file read stdin; other commands support closed stdin.
Device identifiers, credentials and dependency logs are never printed.
Install/update confirm the running nobody identity and requested version after start.
Install/update prepare the screen app before account linking; existing app installs are retained.
Rollback confirms the running nobody identity after the shell restores and starts.
Doctor: read-only checks, at most 15 seconds; clock within 300 seconds of host,
256 MiB free on data, TCP 443 egress as nobody (device nc required).
";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum InstallPath {
    A2,
    Legacy,
}

/// Where an A2 install or update signs in to `ChatGPT`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SignIn {
    /// The bridge runs and the operator signs in on the Echo screen.
    Echo,
    /// `--host-signin`: the bridge parks and the code is shown on this PC.
    Host,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ReclaimCaches {
    Skip,
    Requested,
}

/// Whether install takes a model docs/devices.md lists as untested.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UntestedBoard {
    Refuse,
    /// `--untested-board`.
    Allow,
}

pub struct Options {
    pub command: String,
    pub(crate) requested_version: Option<String>,
    pub install_path: Option<InstallPath>,
    pub from_dir: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub force: bool,
    pub reclaim_caches: ReclaimCaches,
    pub untested_board: UntestedBoard,
    /// Local key file path only; the key itself is read later into `Secret`.
    pub openai_api_key_file: Option<PathBuf>,
    pub sign_in: SignIn,
    pub adb: Option<PathBuf>,
    // Device identifiers deliberately implement neither Debug nor Display.
    pub serial: Option<OsString>,
    pub json: bool,
    pub purge: bool,
    pub timeout_seconds: u64,
    pub release_base: String,
}

impl Options {
    /// # Errors
    /// Returns a fixed category for invalid or conflicting arguments.
    pub fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Self> {
        let mut arguments = arguments.into_iter().peekable();
        let command = arguments.next().ok_or(Failure("usage"))?;
        let command = command.to_str().ok_or(Failure("usage"))?;
        let command = if command == "install" && arguments.next_if(|arg| arg == "--help").is_some() {
            "--help"
        } else {
            command
        };
        if ![
            "install",
            "update",
            "status",
            "rollback",
            "uninstall",
            "doctor",
            "wifi",
            "connection",
            "--help",
            "--version",
        ]
        .contains(&command)
        {
            return Err(Failure("usage"));
        }
        let mut result = Self::defaults(command.to_owned());
        let mut seen = BTreeSet::new();
        while let Some(flag) = arguments.next() {
            let flag = flag.to_str().ok_or(Failure("usage"))?;
            if !seen.insert(flag.to_owned()) || result.command.starts_with("--") {
                return Err(Failure("usage"));
            }
            match flag {
                "--json" => result.json = true,
                "--purge" => result.purge = true,
                "--force" => result.force = true,
                "--host-signin" => result.sign_in = SignIn::Host,
                "--reclaim-caches" => result.reclaim_caches = ReclaimCaches::Requested,
                "--untested-board" => result.untested_board = UntestedBoard::Allow,
                _ => result.value(flag, arguments.next().ok_or(Failure("usage"))?)?,
            }
        }
        result.validate(&seen)?;
        Ok(result)
    }

    fn defaults(command: String) -> Self {
        Self {
            command,
            requested_version: None,
            install_path: None,
            from_dir: None,
            config: None,
            force: false,
            reclaim_caches: ReclaimCaches::Skip,
            untested_board: UntestedBoard::Refuse,
            openai_api_key_file: None,
            sign_in: SignIn::Echo,
            adb: None,
            serial: None,
            json: false,
            purge: false,
            timeout_seconds: 300,
            release_base: RELEASE_BASE.to_owned(),
        }
    }

    fn value(&mut self, flag: &str, value: OsString) -> Result<()> {
        if value.is_empty() || value.to_string_lossy().starts_with("--") {
            return Err(Failure("usage"));
        }
        match flag {
            "--adb" => self.adb = Some(value.into()),
            "--serial" => self.serial = Some(value),
            "--config" => self.config = Some(value.into()),
            "--openai-api-key-file" => self.openai_api_key_file = Some(value.into()),
            "--from-dir" => self.from_dir = Some(value.into()),
            "--version" => {
                self.requested_version = Some(version(value.to_str().ok_or(Failure("usage"))?)?);
            }
            "--install-path" => {
                self.install_path = match value.to_str() {
                    Some("a2") => Some(InstallPath::A2),
                    Some("legacy") => Some(InstallPath::Legacy),
                    _ => return Err(Failure("usage")),
                };
            }
            "--release-base" => self.release_base = value.into_string().map_err(|_| Failure("usage"))?,
            "--timeout-seconds" => {
                self.timeout_seconds = value
                    .to_str()
                    .and_then(|v| v.parse().ok())
                    .filter(|v| *v > 0)
                    .ok_or(Failure("usage"))?;
            }
            _ => return Err(Failure("usage")),
        }
        Ok(())
    }

    pub(crate) fn version(&self) -> &str {
        self.requested_version.as_deref().unwrap_or(VERSION)
    }

    fn validate(&self, seen: &BTreeSet<String>) -> Result<()> {
        let install = matches!(self.command.as_str(), "install" | "update");
        if (self.purge && self.command != "uninstall")
            || (self.install_path.is_some() && self.command != "install")
            || (self.force && (!install || self.config.is_none()))
            || (self.reclaim_caches == ReclaimCaches::Requested && self.command != "install")
            || (self.untested_board == UntestedBoard::Allow && self.command != "install")
            || (self.sign_in == SignIn::Host && !install)
            || (!install
                && [
                    "--version",
                    "--from-dir",
                    "--config",
                    "--release-base",
                    "--openai-api-key-file",
                ]
                .iter()
                .any(|v| seen.contains(*v)))
            || (self.from_dir.is_some() && seen.contains("--version"))
            || (self.from_dir.is_some() && seen.contains("--release-base"))
        {
            return Err(Failure("usage"));
        }
        Ok(())
    }
}

/// Normalize once and reject path syntax, whitespace and malformed `SemVer`.
/// # Errors
/// Returns `invalid_version` for any unsupported release identity.
pub fn version(value: &str) -> Result<String> {
    crate::version::normalized(value).ok_or(Failure("invalid_version"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Options> {
        Options::parse(args.iter().map(OsString::from))
    }

    #[test]
    fn default_is_embedded_and_version_normalizes_once() -> Result<()> {
        assert_eq!(parse(&["install"])?.version(), VERSION);
        assert!(!parse(&["install"])?.force);
        assert_eq!(parse(&["install", "--version", "v1.2.3-rc.1"])?.version(), "1.2.3-rc.1");
        for invalid in ["vv1.2.3", "../1.2.3", "1.2", "01.2.3", "1.2.3-", "1.2.3-01", "1.2.3\n"] {
            assert_eq!(version(invalid), Err(Failure("invalid_version")));
        }
        Ok(())
    }

    #[test]
    fn parser_rejects_conflicts_and_invalid_flags_before_effects() {
        for args in [
            vec!["install", "--json", "--json"],
            vec!["install", "--from-dir", "x", "--version", "1.2.3"],
            vec!["status", "--config", "x"],
            vec!["install", "--purge"],
            vec!["doctor", "--timeout-seconds", "0"],
            vec!["--help", "--json"],
            vec!["install", "--unknown", "x"],
            vec!["install", "--force"],
            vec!["install", "--config", "--force"],
            vec!["install", "--config", "x", "--force", "--force"],
            vec!["install", "--config", "x", "--force", "true"],
            vec!["update", "--force"],
            vec!["status", "--force"],
            vec!["status", "--openai-api-key-file", "key"],
            vec!["doctor", "--openai-api-key-file", "key"],
            vec!["install", "--openai-api-key-file"],
            vec!["install", "--openai-api-key-file", "--json"],
            vec!["install", "--openai-api-key-file", "a", "--openai-api-key-file", "b"],
            vec!["status", "--host-signin"],
            vec!["install", "--host-signin", "--host-signin"],
            vec![
                "install",
                "--config",
                "x",
                "--force",
                "--from-dir",
                "x",
                "--release-base",
                "x",
            ],
        ] {
            assert!(parse(&args).is_err());
        }
    }

    #[test]
    fn api_key_file_is_an_install_or_update_path() -> Result<()> {
        assert_eq!(parse(&["install"])?.openai_api_key_file, None);
        for command in ["install", "update"] {
            let options = parse(&[command, "--openai-api-key-file", "key ü ' ; $.txt"])?;
            assert_eq!(options.openai_api_key_file, Some(PathBuf::from("key ü ' ; $.txt")));
        }
        for command in ["install", "update"] {
            assert!(parse(&[command])?.sign_in == SignIn::Echo);
            assert!(parse(&[command, "--host-signin"])?.sign_in == SignIn::Host);
        }
        for command in ["install", "update"] {
            let forced = parse(&[command, "--config", "c", "--force", "--openai-api-key-file", "k"])?;
            assert!(forced.force);
            assert_eq!(forced.openai_api_key_file, Some(PathBuf::from("k")));
        }
        Ok(())
    }

    #[test]
    fn untested_board_is_off_by_default_and_install_only() -> Result<()> {
        assert_eq!(parse(&["install"])?.untested_board, UntestedBoard::Refuse);
        assert_eq!(
            parse(&["install", "--untested-board"])?.untested_board,
            UntestedBoard::Allow
        );
        for args in [
            vec!["update", "--untested-board"],
            vec!["status", "--untested-board"],
            vec!["install", "--untested-board", "--untested-board"],
        ] {
            assert!(parse(&args).is_err());
        }
        Ok(())
    }

    #[test]
    fn local_paths_are_opaque_arguments() -> Result<()> {
        let options = parse(&[
            "install",
            "--config",
            "space ü ' ; $ config",
            "--force",
            "--adb",
            "adb path",
        ])?;
        assert!(options.force);
        assert_eq!(options.config, Some(PathBuf::from("space ü ' ; $ config")));
        assert_eq!(options.adb, Some(PathBuf::from("adb path")));
        Ok(())
    }
}
