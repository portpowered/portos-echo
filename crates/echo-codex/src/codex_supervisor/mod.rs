//! Private embedded generation ownership. Restarts are explicit and never replay caller work.
mod codex_config;
mod codex_home;
mod local;
use crate::{
    codex_io::RpcIo,
    codex_rpc::{RpcError, RpcState},
};
pub use codex_config::{ExecEnvironment, HomeMode, SupervisorConfig};
use codex_home::ReservedHome;
pub use local::{LocalGeneration, LocalHome, LocalLauncher};
use std::{collections::VecDeque, fmt, sync::Arc};
use tokio::time::{Instant, timeout};

/// Payload-free lifecycle diagnostics. Paths, overrides and stderr stay private.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessError {
    InvalidConfig,
    PrivateHome,
    Unavailable,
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

/// Owns one generation and its typed IO, holding the home lease through shutdown.
pub struct Supervisor {
    config: SupervisorConfig,
    io: Option<LocalIo>,
    restarts: RestartBudget,
    launched: bool,
    ready: bool,
    home: Arc<ReservedHome>,
    launcher: Box<dyn LocalLauncher>,
    generation: Option<Box<dyn LocalGeneration>>,
}

/// RPC state used by the embedded generation.
pub type LocalIo = RpcIo<tokio::io::Empty, tokio::io::Sink>;

impl Supervisor {
    /// Reserve the same exclusive home for an in-process generation.
    /// # Errors
    /// Reject invalid bounds, unsafe paths, unavailable leases or failed auth cleanup.
    pub fn new_local(config: SupervisorConfig, launcher: impl LocalLauncher + 'static) -> Result<Self, ProcessError> {
        RpcState::new(config.limits())?;
        if config.restart_window.is_zero() {
            return Err(ProcessError::InvalidConfig);
        }
        let home = Arc::new(config.prepare()?);
        Ok(Self {
            config,
            io: None,
            restarts: RestartBudget::default(),
            launched: false,
            ready: false,
            home,
            launcher: Box::new(launcher),
            generation: None,
        })
    }

    /// Launch once. The owner retains a cancelled startup until shutdown or restart.
    /// # Errors
    /// Launch or initialization failure.
    pub async fn start(&mut self) -> Result<(), ProcessError> {
        if self.launched {
            return Err(ProcessError::Unavailable);
        }
        self.launched = true;
        self.launch().await
    }

    /// Shut down the previous generation, then initialize a fresh one.
    /// No IDs, pending requests, notifications or tool results cross generations.
    /// # Errors
    /// Exhausted restart budget, cleanup, launch or handshake failure.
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
        let home = LocalHome(self.home.clone());
        let generation = self.generation.insert(self.launcher.launch(&self.config, home));
        let result = timeout(self.config.request_timeout, generation.ready()).await;
        let io = result
            .map_err(|_| RpcError::Deadline)
            .and_then(|result| result)
            .and_then(|transport| RpcIo::new_local(transport, self.config.limits()));
        let io = match io {
            Ok(io) => io,
            Err(error) => {
                self.shutdown().await?;
                return Err(error.into());
            }
        };
        self.io = Some(io);
        self.ready = true;
        Ok(())
    }

    /// Access initialized, bounded IO. Poll it to drive requests and deadlines.
    /// A terminal IO failure requires `shutdown` or explicit `restart` before reuse.
    /// # Errors
    /// No successful handshake in the current generation.
    pub fn io(&mut self) -> Result<&mut LocalIo, ProcessError> {
        if !self.ready {
            return Err(ProcessError::Unavailable);
        }
        self.io.as_mut().ok_or(ProcessError::Unavailable)
    }

    /// Close typed IO and await the generation's shutdown.
    /// # Errors
    /// Returns a failure reported by the generation owner.
    pub async fn shutdown(&mut self) -> Result<(), ProcessError> {
        self.ready = false;
        self.io.take();
        if let Some(generation) = &mut self.generation {
            let result = generation.shutdown().await;
            self.generation.take();
            result?;
        }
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
        let config = || SupervisorConfig::new(parent.join("home"));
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
