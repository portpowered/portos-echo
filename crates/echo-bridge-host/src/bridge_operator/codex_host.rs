//! Runtime admission is separate from offline configuration parsing.
use crate::bridge_connections::{ConnectionBoard, connection_env, sign_in};
use crate::{Error, bridge_presentation::Presentation, bridge_trace::Trace};
use echo_bridge_state::codex_env::{certificates, codex_env};
use echo_codex::codex_supervisor::{ExecEnvironment, HomeMode, ProcessError, Supervisor, SupervisorConfig};
use echo_config::{CodexConfig, CodexExec, LiveMode};
use echo_contracts::secret::Secret;
use echo_signin::{
    OperatorCommand,
    signin_codex::{self, AccountError, Prompt},
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::{Instant, timeout, timeout_at};

/// The ceiling of one account operation, from its start to its last prompt.
pub const ACCOUNT_TIMEOUT: Duration = Duration::from_secs(300);

/// Starts a generation in place of the embedded Codex. Only the bridge's own tests pass one,
/// under their own `cfg(test)`; it answers `None` when no fake is scoped, and the embedded
/// Codex starts.
pub type Launch = fn(SupervisorConfig) -> Option<Result<Supervisor, ProcessError>>;

/// The Codex host configuration one generation starts with.
#[derive(Clone)]
pub struct HostOptions<'a> {
    pub config: &'a CodexConfig,
    pub mode: LiveMode,
    /// On configured starts, the source file whose bytes must survive either mode.
    pub credential_source: Option<&'a Path>,
    pub api_key: Option<&'a Secret<String>>,
    pub routes: Option<&'a super::LocalRoutes>,
    /// Absolute ceiling shared by process, account and device startup.
    pub deadline: Instant,
    /// The bridge's test launch; `None` in production.
    pub launch: Option<Launch>,
}

/// Own startup, cancellation and awaited shutdown around one borrowed generation.
///
/// # Errors
/// The deadline, cancellation, a failed start or shutdown, or the work's own error.
pub async fn run<T>(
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

/// The bridge's fixed diagnostic for a Codex process failure.
#[must_use]
pub fn process_error(error: ProcessError) -> Error {
    match error {
        ProcessError::PrivateHome => Error::CodexHome,
        _ => Error::Unavailable,
    }
}

/// Prepare Codex's process environment (configured trust, `CODEX_HOME` and the
/// connections' secrets, whose files are read here and nowhere later) before
/// starting the operator or voice runtime. A process whose environment differs
/// re-executes its own image once with the values set.
///
/// # Errors
/// Returns a fixed diagnostic if the CA cannot be admitted or exec fails.
pub fn prepare_codex_env(config: &CodexConfig) -> Result<(), Error> {
    let vars = codex_env(config)?;
    if vars.is_empty() {
        return Ok(());
    }
    let vars: Vec<_> = vars
        .into_iter()
        .map(|(name, value)| (name.to_owned(), Some(value)))
        .chain(
            crate::bridge_state::private_dir()
                .iter()
                .flat_map(|private| connection_env(private)),
        )
        .collect();
    crate::bridge_settings::settings_process::ProcessImage::prepare_codex_env(&vars)
}

/// Run an account operation after the voice generation has released its home.
pub(crate) async fn screen_account(
    host: &HostOptions<'_>,
    operation: OperatorCommand,
    cancelled: impl std::future::Future<Output = ()>,
    present: impl FnOnce(&Prompt, Duration) -> Result<(), AccountError>,
) -> Result<(), Error> {
    let deadline = Instant::now() + ACCOUNT_TIMEOUT;
    tokio::pin!(cancelled);
    let supervisor = tokio::select! {
        biased;
        () = &mut cancelled => return Err(Error::Control),
        result = async { routed_supervisor(host.config, host.mode, host.credential_source, host.routes, host.launch) } => result?,
    };
    run(supervisor, cancelled, deadline, async |supervisor| {
        signin_codex::execute(
            supervisor.io().map_err(process_error)?,
            host.mode,
            operation,
            &mut std::io::sink(),
            |prompt| present(prompt, deadline.saturating_duration_since(Instant::now())),
            deadline,
        )
        .await
        .map_err(account_error)
    })
    .await
}

/// Run the Settings page's queued connection sign-in after the voice generation
/// has released its home. The page reads its outcome from the board.
pub(crate) async fn connection_signin(
    host: &HostOptions<'_>,
    board: &ConnectionBoard,
    screen: (Presentation, Trace),
    stop: impl std::future::Future<Output = ()>,
) {
    tokio::pin!(stop);
    if let Ok(mut supervisor) =
        routed_supervisor(host.config, host.mode, host.credential_source, host.routes, host.launch)
    {
        let started = tokio::select! {
            biased;
            () = stop.as_mut() => false,
            started = timeout(ACCOUNT_TIMEOUT, supervisor.start()) => matches!(started, Ok(Ok(()))),
        };
        if started && let Ok(io) = supervisor.io() {
            Box::pin(sign_in(board, screen, io, stop)).await;
        }
        let _ = supervisor.shutdown().await;
    }
    board.give_up();
}

/// The bridge's fixed diagnostic for a failed operator account operation.
#[must_use]
pub fn account_error(error: AccountError) -> Error {
    match error {
        AccountError::Output => Error::Control,
        AccountError::Deadline => Error::Deadline,
        _ => Error::Authorization,
    }
}

/// One generation for this configuration, mode and routing: the test launch's, else the embedded Codex.
///
/// # Errors
/// No configured home, an unadmitted CA bundle, unusable routes or exec token, or a failed launch.
pub fn routed_supervisor(
    config: &CodexConfig,
    mode: LiveMode,
    credential_source: Option<&Path>,
    routes: Option<&super::LocalRoutes>,
    launch: Option<Launch>,
) -> Result<Supervisor, Error> {
    let home = config.home.clone().ok_or(Error::CodexHomeRequired)?;
    if let Some(result) = launch.and_then(|launch| launch(supervisor_config(home.clone(), mode, credential_source))) {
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
    withhold_connection_keys(&mut local);
    if let Some(exec) = &config.exec {
        exec_environment(&mut local, exec)?;
    }
    Supervisor::new_local(local, echo_codex_embed::Embedded).map_err(process_error)
}

/// The Echo's tool switches under the embedded hosts.
pub fn embedded_restrictions(config: &mut SupervisorConfig, web_search: echo_config::WebSearch) {
    super::codex_routes::restrictions(config, web_search);
    disable_embedded_hosts(config);
}

/// Codex's own tool defaults under the Echo's hosts, provider and services:
/// the reference the B2 parity check compares the Echo's tools with.
pub fn embedded_codex_defaults(config: &mut SupervisorConfig, web_search: echo_config::WebSearch) {
    super::codex_routes::services_off(config, web_search);
    disable_embedded_hosts(config);
}

fn disable_embedded_hosts(config: &mut SupervisorConfig) {
    for feature in ["features.code_mode_host", "features.network_proxy.enabled"] {
        config.config_overrides.push((feature.into(), "false".into()));
    }
}

/// Keep the connections' secrets (`ECHO_MCP_<NAME>_KEY`) in this process: Codex
/// drops them from every command's environment, here and in the exec role.
fn withhold_connection_keys(config: &mut SupervisorConfig) {
    config.config_overrides.push((
        "shell_environment_policy.filters".into(),
        r#"{"ECHO_MCP_*"="exclude"}"#.into(),
    ));
}

/// Hand the shell and file tools to the exec role: the core registers its
/// loopback exec-server and stops switching the two tool features off. Threads
/// still select the environment themselves (ADR 0049).
fn exec_environment(config: &mut SupervisorConfig, exec: &CodexExec) -> Result<(), Error> {
    let environment = exec_capability(exec)?;
    enable_shell_tools(config, environment);
    Ok(())
}

/// The exec role's environment, from its token file.
///
/// # Errors
/// The token file is unreadable or not 64 hex digits.
pub fn exec_capability(exec: &CodexExec) -> Result<ExecEnvironment, Error> {
    let token = std::fs::read_to_string(&exec.token_file).map_err(|_| Error::CodexExecToken)?;
    let token = token.trim();
    if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::CodexExecToken);
    }
    Ok(exec_registration(exec, token))
}

/// What the core does with a valid token: register the exec role's
/// environment and stop switching the shell features off.
pub fn lift_shell_switches(config: &mut SupervisorConfig, exec: &CodexExec, token: &str) {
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use echo_bridge_state::codex_env::CODEX_HOME;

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
                routed_supervisor(&config, LiveMode::Chatgpt, None, None, None),
                Err(Error::CodexCaFile)
            ));
        }
        assert_eq!(Error::CodexCaFile.to_string(), "codex.ca_file: unavailable");
        assert!(!home.exists());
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
