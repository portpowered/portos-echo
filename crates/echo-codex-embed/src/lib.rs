//! In-process Codex app-server adapter for Echo.
#![cfg(all(feature = "embedded", any(target_os = "linux", target_os = "android")))]

mod cloud;
mod cloud_wham;
mod declarations;
mod exec_server;
mod generation;
mod startup;
mod transport;

pub use cloud::{
    CloudEnvironment, CloudError, CloudFuture, CloudTaskDetail, CloudTaskRow, CloudTasks, CreatedCloudTask, DiffCounts,
};
pub use cloud_wham::Wham;
pub use declarations::tool_declarations;
pub use exec_server::{ExecMetadata, ExecServeError, FileMetadata, helpers, serve};
pub use generation::Embedded;

/// The directory embedded Codex keeps MCP OAuth tokens (`.credentials.json`)
/// and their locks in, by Codex's own resolution: `$CODEX_HOME`, else
/// `~/.codex`. The home the app server is configured with does not move it.
/// # Errors
/// Codex's error when `CODEX_HOME` names no directory or no home is known.
pub fn mcp_credentials_home() -> std::io::Result<std::path::PathBuf> {
    codex_core::config::find_codex_home().map(|home| home.to_path_buf())
}

/// Write the selected Codex release's license and complete NOTICE.
/// # Errors
/// Return any error from the output writer.
pub fn notices(out: &mut impl std::io::Write) -> std::io::Result<()> {
    out.write_all(include_bytes!("../../../.cache/codex-embed/LICENSE"))?;
    out.write_all(include_bytes!("../../../.cache/codex-embed/NOTICE"))
}
