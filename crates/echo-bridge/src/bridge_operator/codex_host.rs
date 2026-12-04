//! Runtime admission is separate from offline configuration parsing.
use crate::Error;
use echo_codex::codex_supervisor::{ExecEnvironment, HomeMode, ProcessError, Supervisor, SupervisorConfig};
use echo_config::{CodexConfig, CodexExec, LiveMode};
use echo_contracts::secret::Secret;
use std::path::{Path, PathBuf};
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

/// Prepare configured trust before starting the operator or voice runtime.
///
/// # Errors
/// Returns a fixed diagnostic if the path cannot be admitted or exec fails.
pub fn prepare_codex_ca(config: &CodexConfig) -> Result<(), Error> {
    if config.home.is_some()
        && let Some(path) = &config.ca_file
    {
        let bundle = certificates(path)?;
        let pem = std::fs::read(path).map_err(|_| Error::CodexCaFile)?;
        if reqwest::Certificate::from_pem_bundle(&pem)
            .map_err(|_| Error::CodexCaFile)?
            .is_empty()
        {
            return Err(Error::CodexCaFile);
        }
        crate::bridge_settings::settings_process::ProcessImage::prepare_codex_ca(&bundle)?;
    }
    Ok(())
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
    let token = std::fs::read_to_string(&exec.token_file).map_err(|_| Error::CodexExecToken)?;
    let token = token.trim();
    if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::CodexExecToken);
    }
    lift_shell_switches(config, exec, token);
    Ok(())
}

/// What the core does with a valid token: register the exec role's
/// environment and stop switching the shell features off.
pub(super) fn lift_shell_switches(config: &mut SupervisorConfig, exec: &CodexExec, token: &str) {
    config
        .config_overrides
        .retain(|(key, _)| !matches!(key.as_str(), "features.shell_tool" | "features.unified_exec"));
    config.exec_environment = Some(ExecEnvironment {
        url: format!("ws://{}", exec.listen),
        bearer: Secret::new(token.to_owned()),
    });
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
            assert_eq!(prepare_codex_ca(&config), Err(Error::CodexCaFile));
            assert!(matches!(
                routed_supervisor(&config, LiveMode::Chatgpt, None, None),
                Err(Error::CodexCaFile)
            ));
        }
        assert_eq!(Error::CodexCaFile.to_string(), "codex.ca_file: unavailable");
        assert!(!home.exists());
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
