//! Runtime admission is separate from offline configuration parsing.
use crate::Error;
use echo_codex::codex_supervisor::{ExecEnvironment, HomeMode, ProcessError, Supervisor, SupervisorConfig};
use echo_config::{CodexConfig, CodexExec, LiveMode};
use echo_contracts::secret::Secret;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};
use tokio::time::{Instant, timeout_at};
#[cfg(all(test, target_os = "linux"))]
tokio::task_local! {
    pub(crate) static TEST_LAUNCHER: Box<dyn Fn(SupervisorConfig) -> Result<Supervisor, ProcessError> + Send + Sync>;
}

/// Own startup, cancellation and awaited shutdown around one borrowed generation.
pub(crate) async fn run<T>(
    mut supervisor: Supervisor,
    cancelled: impl std::future::Future<Output = ()>,
    deadline: Instant,
    work: impl AsyncFnOnce(&mut Supervisor) -> Result<T, Error>,
) -> Result<T, Error> {
    let operation = async {
        if Instant::now() >= deadline {
            return Err(Error::Deadline);
        }
        timeout_at(deadline, supervisor.start())
            .await
            .map_err(|_| Error::Deadline)?
            .map_err(process_error)?;
        work(&mut supervisor).await
    };
    let result = tokio::select! {
        biased;
        () = cancelled => Err(Error::Control),
        result = operation => result,
    };
    // Retire the generation before releasing the private home lease.
    supervisor.shutdown().await.map_err(process_error)?;
    result
}

pub(crate) fn process_error(error: ProcessError) -> Error {
    match error {
        ProcessError::PrivateHome => Error::CodexHome,
        _ => Error::Unavailable,
    }
}

/// The variable embedded Codex resolves its MCP OAuth token store
/// (`.credentials.json`) and the store's locks from. Codex reads it from the
/// process environment, never from the home it is configured with.
pub(crate) const CODEX_HOME: &str = "CODEX_HOME";

/// Prepare Codex's process environment (configured trust and `CODEX_HOME`)
/// before starting the operator or voice runtime. A process whose environment
/// differs re-executes its own image once with the values set.
///
/// # Errors
/// Returns a fixed diagnostic if the CA cannot be admitted or exec fails.
pub fn prepare_codex_env(config: &CodexConfig) -> Result<(), Error> {
    let vars = codex_env(config)?;
    if vars.is_empty() {
        return Ok(());
    }
    crate::bridge_settings::settings_process::ProcessImage::prepare_codex_env(&vars)
}

/// What embedded Codex must find in the environment for this config.
/// `CODEX_HOME` is the configured `codex.home` in both live modes: API-key
/// mode configures the app server with the `<home>-api-key` sibling, but its
/// MCP tokens still follow `CODEX_HOME`, so connection tokens, disconnect and
/// last-good all use one directory. A home whose parent is missing cannot be
/// reserved (the supervisor refuses it), so there is nothing to point Codex at.
pub(crate) fn codex_env(config: &CodexConfig) -> Result<Vec<(&'static str, OsString)>, Error> {
    let Some(home) = &config.home else {
        return Ok(Vec::new());
    };
    let mut vars = Vec::new();
    if let Some(path) = &config.ca_file {
        let bundle = certificates(path)?;
        let pem = std::fs::read(path).map_err(|_| Error::CodexCaFile)?;
        if reqwest::Certificate::from_pem_bundle(&pem)
            .map_err(|_| Error::CodexCaFile)?
            .is_empty()
        {
            return Err(Error::CodexCaFile);
        }
        vars.push(("CODEX_CA_CERTIFICATE", bundle.into()));
    }
    if home.parent().is_some_and(Path::is_dir) {
        vars.push((CODEX_HOME, home.clone().into_os_string()));
    }
    Ok(vars)
}

pub(crate) fn routed_supervisor(
    config: &CodexConfig,
    mode: LiveMode,
    credential_source: Option<&Path>,
    routes: Option<&super::LocalRoutes>,
) -> Result<Supervisor, Error> {
    let home = config.home.clone().ok_or(Error::CodexHomeRequired)?;
    #[cfg(all(test, target_os = "linux"))]
    if let Ok(result) =
        TEST_LAUNCHER.try_with(|launch| launch(supervisor_config(home.clone(), mode, credential_source)))
    {
        return result.map_err(process_error);
    }
    if let Some(path) = config.ca_file.as_deref() {
        let bundle = certificates(path)?;
        if std::env::var("CODEX_CA_CERTIFICATE").as_deref() != Ok(bundle.as_str()) {
            return Err(Error::CodexCaFile);
        }
    }
    let mut local = supervisor_config(home, mode, credential_source);
    if let Some(routes) = routes {
        routes.configure(&mut local, config.web_search);
        routes.check_embedded_environment()?;
        disable_embedded_hosts(&mut local);
    } else {
        embedded_restrictions(&mut local, config.web_search);
        super::codex_routes::apps(&mut local, mode);
    }
    if let Some(exec) = &config.exec {
        exec_environment(&mut local, exec)?;
    }
    Supervisor::new_local(local, echo_codex_embed::Embedded).map_err(process_error)
}

pub(super) fn embedded_restrictions(config: &mut SupervisorConfig, web_search: echo_config::WebSearch) {
    super::codex_routes::restrictions(config, web_search);
    disable_embedded_hosts(config);
}

/// Codex's own tool defaults under the Echo's hosts, provider and services:
/// the reference the B2 parity check compares the Echo's tools with.
pub(super) fn embedded_codex_defaults(config: &mut SupervisorConfig, web_search: echo_config::WebSearch) {
    super::codex_routes::services_off(config, web_search);
    disable_embedded_hosts(config);
}

fn disable_embedded_hosts(config: &mut SupervisorConfig) {
    for feature in ["features.code_mode_host", "features.network_proxy.enabled"] {
        config.config_overrides.push((feature.into(), "false".into()));
    }
}

/// Hand the shell and file tools to the exec role: the core registers its
/// loopback exec-server and stops switching the two tool features off. Threads
/// still select the environment themselves (ADR 0049).
fn exec_environment(config: &mut SupervisorConfig, exec: &CodexExec) -> Result<(), Error> {
    let environment = exec_capability(exec)?;
    enable_shell_tools(config, environment);
    Ok(())
}

pub(crate) fn exec_capability(exec: &CodexExec) -> Result<ExecEnvironment, Error> {
    let token = std::fs::read_to_string(&exec.token_file).map_err(|_| Error::CodexExecToken)?;
    let token = token.trim();
    if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::CodexExecToken);
    }
    Ok(exec_registration(exec, token))
}

/// What the core does with a valid token: register the exec role's
/// environment and stop switching the shell features off.
pub(super) fn lift_shell_switches(config: &mut SupervisorConfig, exec: &CodexExec, token: &str) {
    enable_shell_tools(config, exec_registration(exec, token));
}

fn exec_registration(exec: &CodexExec, token: &str) -> ExecEnvironment {
    ExecEnvironment {
        url: format!("ws://{}", exec.listen),
        bearer: Secret::new(token.to_owned()),
    }
}

fn enable_shell_tools(config: &mut SupervisorConfig, environment: ExecEnvironment) {
    config
        .config_overrides
        .retain(|(key, _)| !matches!(key.as_str(), "features.shell_tool" | "features.unified_exec"));
    config.exec_environment = Some(environment);
}

fn supervisor_config(home: PathBuf, mode: LiveMode, credential_source: Option<&Path>) -> SupervisorConfig {
    let mut config = SupervisorConfig::new(home);
    config.home_mode = match mode {
        LiveMode::Chatgpt => HomeMode::Chatgpt,
        LiveMode::ApiKey => HomeMode::ApiKey,
    };
    config.credential_source = credential_source.map(Path::to_path_buf);
    config
}

/// Runtime admission of `codex.ca_file`: an absolute, existing regular file.
fn certificates(path: &Path) -> Result<String, Error> {
    let metadata = path.metadata().map_err(|_| Error::CodexCaFile)?;
    if !path.is_absolute() || !metadata.is_file() {
        return Err(Error::CodexCaFile);
    }
    path.to_str().map(str::to_owned).ok_or(Error::CodexCaFile)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn embedded_ca_bundle_requires_the_same_path_at_process_launch() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let mut config = CodexConfig {
            home: Some(home.clone()),
            ..CodexConfig::default()
        };
        let invalid = root.path().join("invalid.pem");
        std::fs::write(&invalid, "invalid PEM bundle").unwrap();
        for path in [root.path().join("absent.pem"), root.path().to_path_buf(), invalid] {
            config.ca_file = Some(path);
            assert_eq!(prepare_codex_env(&config), Err(Error::CodexCaFile));
            assert!(matches!(
                routed_supervisor(&config, LiveMode::Chatgpt, None, None),
                Err(Error::CodexCaFile)
            ));
        }
        assert_eq!(Error::CodexCaFile.to_string(), "codex.ca_file: unavailable");
        assert!(!home.exists());
    }

    /// T1: `CODEX_HOME` is the configured home itself, never the API-key
    /// sibling, and is where connection tokens are looked for.
    #[test]
    fn codex_env_points_codex_home_at_the_configured_home() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("codex-home");
        let mut config = CodexConfig::default();
        assert_eq!(codex_env(&config), Ok(Vec::new()));
        config.home = Some(home.clone());
        assert_eq!(
            codex_env(&config),
            Ok(vec![(CODEX_HOME, home.clone().into_os_string())])
        );
        config.home = Some(root.path().join("absent/codex-home"));
        assert_eq!(codex_env(&config), Ok(Vec::new()));
    }

    /// T3: after the bridge prepares its environment, Codex's own resolver
    /// (`$CODEX_HOME`, else `~/.codex`) names the configured home. The child
    /// starts without `CODEX_HOME`; its first image re-executes itself.
    #[cfg(target_os = "linux")]
    #[test]
    fn t3_prepared_codex_resolves_the_configured_home() {
        const CHILD: &str = "ECHO_CODEX_HOME_EXEC_WITNESS";
        const NAME: &str = "t3_prepared_codex_resolves_the_configured_home";
        if let Some(home) = std::env::var_os(CHILD) {
            let config = CodexConfig {
                home: Some(PathBuf::from(home)),
                ..CodexConfig::default()
            };
            prepare_codex_env(&config).unwrap();
            let resolved = echo_codex_embed::mcp_credentials_home().unwrap();
            let pid = std::process::id();
            let line = serde_json::json!({"pid": pid, "resolved": resolved});
            std::io::Write::write_all(
                &mut std::io::stdout(),
                format!("CODEX_HOME_WITNESS {line}\n").as_bytes(),
            )
            .unwrap();
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("codex-home");
        std::fs::create_dir(&home).unwrap();
        let (_, module) = module_path!().split_once("::").unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("{module}::{NAME}"), "--nocapture"])
            .env(CHILD, &home)
            .env_remove(CODEX_HOME)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let stdout = String::from_utf8(output.stdout).unwrap();
        let lines: Vec<_> = stdout
            .lines()
            .filter_map(|line| line.strip_prefix("CODEX_HOME_WITNESS "))
            .collect();
        assert_eq!(lines.len(), 1, "{stdout}");
        let witness: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(witness["pid"], pid);
        assert_eq!(witness["resolved"], serde_json::json!(home.canonicalize().unwrap()));
    }

    #[test]
    fn exec_environment_needs_the_token_and_lifts_only_the_shell_switches() {
        let root = tempfile::tempdir().unwrap();
        let exec = CodexExec {
            listen: "127.0.0.1:16910".parse().unwrap(),
            token_file: root.path().join("exec-token.txt"),
            workspace: root.path().join("workspace"),
        };
        let shell = |config: &SupervisorConfig| {
            let mut keys: Vec<_> = config
                .config_overrides
                .iter()
                .filter(|(key, _)| key.starts_with("features.shell_tool") || key.starts_with("features.unified_exec"))
                .map(|(key, value)| format!("{key}={value}"))
                .collect();
            keys.sort();
            keys
        };
        let mut config = supervisor_config(root.path().join("home"), LiveMode::Chatgpt, None);
        embedded_restrictions(&mut config, echo_config::WebSearch::default());
        assert_eq!(
            shell(&config),
            ["features.shell_tool=false", "features.unified_exec=false"]
        );
        let before = config.config_overrides.len();
        for token in [None, Some("short"), Some(&*"g".repeat(64))] {
            if let Some(token) = token {
                std::fs::write(&exec.token_file, token).unwrap();
            }
            assert_eq!(exec_environment(&mut config, &exec), Err(Error::CodexExecToken));
            assert_eq!(config.config_overrides.len(), before);
            assert!(config.exec_environment.is_none());
        }
        let token = "ab".repeat(32);
        std::fs::write(&exec.token_file, format!("{token}\n")).unwrap();
        exec_environment(&mut config, &exec).unwrap();
        assert_eq!(shell(&config), Vec::<String>::new());
        assert_eq!(config.config_overrides.len(), before - 2);
        let environment = config.exec_environment.unwrap();
        assert_eq!(environment.url, "ws://127.0.0.1:16910");
        assert_eq!(environment.bearer.expose(), &token);
        assert_eq!(Error::CodexExecToken.to_string(), "codex.exec.token_file: unavailable");
    }
}
