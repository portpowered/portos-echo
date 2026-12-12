//! The shared Codex fixture's private root and embedded proxy environment.
use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};
use tokio::process::Command;

/// A private external fixture owner, never a repository credential directory.
pub struct Root(pub PathBuf);
impl Root {
    /// # Errors
    /// Returns the failure as text, such as `m2: private parent unavailable`.
    pub fn new() -> Result<Self, String> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir()
            .canonicalize()
            .map_err(|_| "m2: private parent unavailable")?
            .join(format!(
                "echo-m2-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        Self::create(path)
    }

    /// # Errors
    /// Returns the failure as text, such as `m2: cannot create private root`.
    pub fn create(path: PathBuf) -> Result<Self, String> {
        let builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder.create(&path).map_err(|_| "m2: cannot create private root")?;
        }
        let root = Self(path);
        Ok(root)
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn embedded_environment(command: &mut Command, origin: &str) {
    command.env("CODEX_REFRESH_TOKEN_URL_OVERRIDE", format!("{origin}/token"));
    for key in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ] {
        command.env(key, origin);
    }
    command.env("NO_PROXY", "127.0.0.1").env("no_proxy", "127.0.0.1");
}
