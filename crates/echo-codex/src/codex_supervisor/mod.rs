//! Private child ownership. Restarts are explicit and never replay caller work.
mod codex_config;
mod codex_home;
mod local;
use crate::{
    codex_io::RpcIo,
    codex_protocol::initialize_params,
    codex_rpc::{RpcError, RpcState},
};
pub use codex_config::{HomeMode, Launch, SupervisorConfig};
use codex_home::ReservedHome;
pub use local::{LocalGeneration, LocalHome, LocalLauncher};
use std::{collections::VecDeque, fmt, process::Stdio, sync::Arc};
use tokio::{
    process::{Child, ChildStdin, ChildStdout, Command},
    time::{Instant, timeout},
};

/// Payload-free lifecycle diagnostics. Paths, overrides and stderr stay private.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessError {
    InvalidConfig,
    PrivateHome,
    Spawn,
    Unavailable,
    Reap,
    Rpc(RpcError),
}
impl fmt::Display for ProcessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Codex process: {self:?}")
    }
}
impl std::error::Error for ProcessError {}
impl From<RpcError> for ProcessError {
    fn from(value: RpcError) -> Self {
        Self::Rpc(value)
    }
}

/// Owns one child and its IO. `start`/`restart` initialize before exposing IO.
/// The home remains on disk between launches.
/// Explicit `shutdown` awaits reaping; Drop kills, with Tokio's best-effort reap.
pub struct Supervisor {
    config: SupervisorConfig,
    child: Option<Child>,
    io: Option<RpcIo<ChildStdout, ChildStdin>>,
    restarts: RestartBudget,
    launched: bool,
    ready: bool,
    environment: Vec<(String, String)>,
    home: Arc<ReservedHome>,
    local: Option<LocalOwner>,
}

struct LocalOwner {
    launcher: Box<dyn LocalLauncher>,
    generation: Option<Box<dyn LocalGeneration>>,
}

impl Supervisor {
    /// Reserve the private external home and prepare its working directory.
    /// # Errors
    /// Reject invalid bounds, unsafe paths, unavailable leases or failed auth cleanup.
    pub fn new(config: SupervisorConfig) -> Result<Self, ProcessError> {
        if !config.binary.is_absolute() {
            return Err(ProcessError::InvalidConfig);
        }
        Self::prepare(config, None)
    }

    /// Reserve the same exclusive home for an in-process generation.
    /// # Errors
    /// Reject invalid bounds, unsafe paths, unavailable leases or failed auth cleanup.
    pub fn new_local(config: SupervisorConfig, launcher: impl LocalLauncher + 'static) -> Result<Self, ProcessError> {
        Self::prepare(
            config,
            Some(LocalOwner {
                launcher: Box::new(launcher),
                generation: None,
            }),
        )
    }

    fn prepare(config: SupervisorConfig, local: Option<LocalOwner>) -> Result<Self, ProcessError> {
        RpcState::new(config.limits())?;
        if config.restart_window.is_zero() {
            return Err(ProcessError::InvalidConfig);
        }
        let home = Arc::new(config.prepare()?);
        Ok(Self {
            config,
            child: None,
            io: None,
            restarts: RestartBudget::default(),
            launched: false,
            ready: false,
            environment: Vec::new(),
            home,
            local,
        })
    }

    /// Supply process-local proxy or certificate settings without changing the
    /// host environment. Provider credentials must use the account RPC surface.
    /// # Errors
    /// Only routing/certificate keys are accepted, and only before first launch.
    pub fn set_environment(&mut self, key: &str, value: String) -> Result<(), ProcessError> {
        let refresh = key == "CODEX_REFRESH_TOKEN_URL_OVERRIDE";
        let refresh_target = value
            .strip_prefix("http://")
            .and_then(|url| url.strip_suffix("/token"))
            .and_then(|authority| {
                authority
                    .strip_prefix("127.0.0.1:")
                    .or_else(|| authority.strip_prefix("[::1]:"))
            })
            .filter(|port| !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|port| port.parse::<u16>().ok())
            .is_some_and(|port| port != 0);
        let allowed = matches!(
            key.to_ascii_uppercase().as_str(),
            "HTTP_PROXY" | "HTTPS_PROXY" | "ALL_PROXY" | "NO_PROXY" | "SSL_CERT_FILE"
        );
        let duplicate = self.environment.iter().any(|(name, _)| name == key);
        if self.launched
            || self.local.is_some()
            || !(allowed || refresh && refresh_target && !duplicate)
            || value.contains('\0')
        {
            return Err(ProcessError::InvalidConfig);
        }
        self.environment.push((key.into(), value));
        Ok(())
    }

    /// Launch once. Cancellation leaves a kill-on-drop child owned by this object;
    /// it cannot expose uninitialized IO and must be restarted or shut down.
    /// # Errors
    /// Spawn, initialization and flushed initialized-notification failures.
    pub async fn start(&mut self) -> Result<(), ProcessError> {
        if self.launched {
            return Err(ProcessError::Unavailable);
        }
        self.launched = true;
        self.launch().await
    }

    /// Terminate/reap the previous generation, then initialize a fresh one.
    /// No IDs, pending requests, notifications or tool results cross generations.
    /// # Errors
    /// Exhausted restart budget, cleanup, spawn or handshake failure.
    pub async fn restart(&mut self) -> Result<(), ProcessError> {
        if !self.launched {
            return self.start().await;
        }
        self.shutdown().await?;
        self.restarts
            .admit(Instant::now(), self.config.restart_limit, self.config.restart_window)?;
        self.launch().await
    }

    async fn launch(&mut self) -> Result<(), ProcessError> {
        let result = if self.local.is_some() {
            self.launch_local().await
        } else {
            self.launch_child().await
        };
        if result.is_err() {
            self.shutdown().await?;
        }
        result
    }

    async fn launch_local(&mut self) -> Result<(), ProcessError> {
        let local = self.local.as_mut().ok_or(ProcessError::Unavailable)?;
        let home = LocalHome(self.home.clone());
        let generation = local.generation.insert(local.launcher.launch(&self.config, home));
        let transport = timeout(self.config.request_timeout, generation.ready())
            .await
            .map_err(|_| RpcError::Deadline)??;
        self.io = Some(RpcIo::new_local(transport, self.config.limits())?);
        self.ready = true;
        Ok(())
    }

    async fn launch_child(&mut self) -> Result<(), ProcessError> {
        let mut command = self.command();
        let mut child = command.spawn().map_err(|_| ProcessError::Spawn)?;
        let pipes = child.stdout.take().zip(child.stdin.take());
        self.child = Some(child);
        self.handshake(pipes).await
    }

    async fn handshake(&mut self, pipes: Option<(ChildStdout, ChildStdin)>) -> Result<(), ProcessError> {
        let (reader, writer) = pipes.ok_or(ProcessError::Spawn)?;
        self.io = Some(RpcIo::new(reader, writer, self.config.limits())?);
        let io = self.io.as_mut().ok_or(ProcessError::Unavailable)?;
        let id = io.begin_request("initialize", &initialize_params())?;
        io.wait_reply(&id).await?;
        io.notify("initialized")?;
        io.flush().await?;
        self.ready = true;
        Ok(())
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.config.binary);
        if self.config.launch == Launch::Subcommand {
            command.arg("app-server");
        }
        command.args(["--listen", "stdio://"]);
        for (key, value) in &self.config.config_overrides {
            command.arg("-c").arg(format!("{key}={value}"));
        }
        command.env_clear();
        for key in ["PATH", "TEMP", "TMP"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        command.envs(self.environment.iter().map(|(k, v)| (k, v)));
        command.env("CODEX_HOME", &self.home.path);
        command.env("HOME", &self.home.path);
        command.current_dir(self.home.cwd());
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        command.kill_on_drop(true);
        command
    }

    /// Access initialized, bounded IO. Poll it to drive requests and deadlines.
    /// A terminal IO failure requires `shutdown` or explicit `restart` before reuse.
    /// # Errors
    /// No successful handshake in the current generation.
    pub fn io(&mut self) -> Result<&mut RpcIo<ChildStdout, ChildStdin>, ProcessError> {
        if !self.ready {
            return Err(ProcessError::Unavailable);
        }
        self.io.as_mut().ok_or(ProcessError::Unavailable)
    }

    #[must_use]
    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().and_then(Child::id)
    }

    /// Close pipes, signal termination and await child reaping within the timeout.
    /// # Errors
    /// Failure to terminate/reap; the child stays owned for another cleanup attempt.
    pub async fn shutdown(&mut self) -> Result<(), ProcessError> {
        self.ready = false;
        self.io.take();
        if let Some(local) = &mut self.local
            && let Some(generation) = &mut local.generation
        {
            let result = generation.shutdown().await;
            local.generation.take();
            result?;
        }
        if let Some(child) = &mut self.child {
            child.start_kill().map_err(|_| ProcessError::Reap)?;
            timeout(self.config.request_timeout, child.wait())
                .await
                .map_err(|_| ProcessError::Reap)?
                .map_err(|_| ProcessError::Reap)?;
        }
        self.child.take();
        Ok(())
    }
}

#[derive(Default)]
struct RestartBudget(VecDeque<Instant>);

impl RestartBudget {
    fn admit(&mut self, now: Instant, limit: u32, window: std::time::Duration) -> Result<(), ProcessError> {
        self.0.retain(|at| now.duration_since(*at) < window);
        if self.0.len() >= limit as usize {
            return Err(ProcessError::Unavailable);
        }
        self.0.push_back(now);
        Ok(())
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.io.take();
        let reaped = self.child.as_mut().is_none_or(|child| {
            let _ = child.start_kill();
            matches!(child.try_wait(), Ok(Some(_)))
        });
        if reaped && self.local.is_none() {
            // Unlock the shared open description before any inherited copy closes.
            self.home.unlock();
        }
    }
}

#[cfg(test)]
mod codex_restart_tests {
    use super::*;

    struct PendingStart;

    impl LocalLauncher for PendingStart {
        fn launch(&self, _: &SupervisorConfig, home: LocalHome) -> Box<dyn LocalGeneration> {
            Box::new(PendingGeneration { _home: home })
        }
    }

    struct PendingGeneration {
        _home: LocalHome,
    }

    impl LocalGeneration for PendingGeneration {
        fn ready(&mut self) -> crate::codex_io::LocalFuture<'_, Box<dyn crate::codex_io::LocalTransport>> {
            Box::pin(std::future::pending())
        }

        fn shutdown(&mut self) -> crate::codex_io::LocalFuture<'_, ()> {
            Box::pin(std::future::ready(Ok(())))
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancelled_embedded_start_keeps_the_home_until_shutdown_then_reopens()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::DirBuilderExt;
        use std::task::{Context, Waker};

        let nonce = echo_core_api::Clock::now(&echo_core_api::SystemClock)
            .wall
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let parent = std::env::temp_dir().join(format!("echo-local-lease-{}-{nonce}", std::process::id()));
        std::fs::DirBuilder::new().mode(0o700).create(&parent)?;
        let config = || SupervisorConfig::new(std::path::PathBuf::new(), parent.join("home"));
        let mut owner = Supervisor::new_local(config(), PendingStart)?;
        {
            let mut starting = std::pin::pin!(owner.start());
            assert!(
                starting
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending()
            );
        }
        assert!(owner.pid().is_none());
        assert!(matches!(owner.io(), Err(ProcessError::Unavailable)));
        assert!(matches!(
            Supervisor::new_local(config(), PendingStart),
            Err(ProcessError::PrivateHome)
        ));
        owner.shutdown().await?;
        drop(owner);
        drop(Supervisor::new_local(config(), PendingStart)?);
        std::fs::remove_dir_all(parent)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn drop_releases_home_with_retained_open_description() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::DirBuilderExt;
        let nonce = echo_core_api::Clock::now(&echo_core_api::SystemClock)
            .wall
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let parent = std::env::temp_dir().join(format!("echo-lease-{}-{nonce}", std::process::id()));
        std::fs::DirBuilder::new().mode(0o700).create(&parent)?;
        let binary = std::env::current_exe()?;
        let config = || SupervisorConfig::new(binary.clone(), parent.join("home"));
        let owner = Supervisor::new(config())?;
        let retained = owner.home.base_lease.try_clone()?;
        assert!(matches!(Supervisor::new(config()), Err(ProcessError::PrivateHome)));
        drop(owner);
        let next = Supervisor::new(config());
        assert!(
            next.is_ok(),
            "dropped owner must release home despite retained description"
        );
        let next = next?;
        assert!(matches!(retained.try_lock(), Err(std::fs::TryLockError::WouldBlock)));
        drop(next);
        retained.try_lock()?;
        retained.unlock()?;
        drop(retained);
        std::fs::remove_dir_all(parent)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    #[allow(clippy::disallowed_methods, reason = "Host time for test")]
    fn launch_form_selects_argv_and_the_work_directory_is_owner_only() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let parent = std::env::temp_dir().join(format!("echo-launch-{}-{nonce}", std::process::id()));
        std::fs::DirBuilder::new().mode(0o700).create(&parent)?;
        for (launch, expected) in [
            (
                Launch::Subcommand,
                &["app-server", "--listen", "stdio://", "-c", "a=1"][..],
            ),
            (Launch::Standalone, &["--listen", "stdio://", "-c", "a=1"][..]),
        ] {
            let mut config = SupervisorConfig::new(std::env::current_exe()?, parent.join(format!("{launch:?}")));
            assert_eq!(config.launch, Launch::Subcommand);
            config.launch = launch;
            config.config_overrides.push(("a".into(), "1".into()));
            let mut owner = Supervisor::new(config)?;
            owner.set_environment("SSL_CERT_FILE", "/synthetic/ca.pem".into())?;
            let command = owner.command();
            let command = command.as_std();
            assert_eq!(command.get_args().collect::<Vec<_>>(), expected);
            let certificate = command.get_envs().find(|(key, _)| *key == "SSL_CERT_FILE");
            assert_eq!(
                certificate.and_then(|(_, value)| value),
                Some(std::ffi::OsStr::new("/synthetic/ca.pem"))
            );
            let work = std::fs::metadata(owner.home.cwd())?;
            assert_eq!(work.permissions().mode() & 0o777, 0o700);
        }
        std::fs::remove_dir_all(parent)?;
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn restart_budget_expires_at_window_boundary() -> Result<(), ProcessError> {
        let window = std::time::Duration::from_secs(60);
        let mut budget = RestartBudget::default();
        budget.admit(Instant::now(), 2, window)?;
        budget.admit(Instant::now(), 2, window)?;
        assert_eq!(budget.admit(Instant::now(), 2, window), Err(ProcessError::Unavailable));
        tokio::time::advance(window).await;
        budget.admit(Instant::now(), 2, window)?;
        budget.admit(Instant::now(), 2, window)?;
        assert_eq!(budget.admit(Instant::now(), 2, window), Err(ProcessError::Unavailable));
        assert_eq!(
            RestartBudget::default().admit(Instant::now(), 0, window),
            Err(ProcessError::Unavailable)
        );
        Ok(())
    }
}
