//! In-process Codex app-server adapter for Echo.
#![cfg(all(feature = "embedded", any(target_os = "linux", target_os = "android")))]

mod declarations;
mod exec_server;
mod generation;
mod startup;
mod transport;

pub use declarations::tool_declarations;
pub use exec_server::{ExecServeError, helpers, serve};
pub use generation::Embedded;

/// Write the selected Codex release's license and complete NOTICE.
/// # Errors
/// Return any error from the output writer.
pub fn notices(out: &mut impl std::io::Write) -> std::io::Result<()> {
    out.write_all(include_bytes!("../../../.cache/codex-embed/LICENSE"))?;
    out.write_all(include_bytes!("../../../.cache/codex-embed/NOTICE"))
}
