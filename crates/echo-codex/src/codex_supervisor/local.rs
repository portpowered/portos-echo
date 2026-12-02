//! The embedded app server's lifecycle plugs into the ordinary supervisor.
use super::{SupervisorConfig, codex_home::ReservedHome};
use crate::codex_io::{LocalFuture, LocalTransport};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// Keeps the private home reserved until the generation has shut down.
pub struct LocalHome(pub(super) Arc<ReservedHome>);

impl LocalHome {
    /// The reserved, mode-specific Codex home.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0.path
    }

    /// The isolated working directory inside that home.
    #[must_use]
    pub fn cwd(&self) -> PathBuf {
        self.0.cwd()
    }
}

/// Creates a managed generation before waiting for its initialization.
pub trait LocalLauncher: Send {
    fn launch(&self, config: &SupervisorConfig, home: LocalHome) -> Box<dyn LocalGeneration>;
}

/// Owns startup and teardown even if the caller cancels its readiness wait.
pub trait LocalGeneration: Send {
    fn ready(&mut self) -> LocalFuture<'_, Box<dyn LocalTransport>>;
    fn shutdown(&mut self) -> LocalFuture<'_, ()>;
}
