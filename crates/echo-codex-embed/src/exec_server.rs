//! The exec role's server: Codex's own exec-server, embedded in the one binary
//! (B2, ADR 0049). The core connects to it over loopback with a capability token.
use codex_exec_server::{
    CODEX_ARG0_EXEC_HELPER_ARG1, CODEX_FS_HELPER_ARG1, ExecServerRuntimeOptions, ExecServerTelemetry,
    RequestDispatchMode, run_arg0_exec_helper_main, run_fs_helper_main, run_main_with_telemetry,
};
use codex_http_client::{HttpClientFactory, OutboundProxyPolicy};
use codex_websocket_auth::{WebsocketAuthConfig, WebsocketAuthSettings, WebsocketCapabilityTokenSource};
use std::{ffi::OsString, net::SocketAddr};

/// Why the exec-server stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecServeError {
    /// The current executable could not be named for helper re-execution.
    SelfExe,
    /// The listener failed or the server ended with an error.
    Serve,
}

/// Run a helper mode the exec-server re-executes this binary for, and never
/// return when `args` names one. Call before any thread or runtime starts.
pub fn helpers(args: &[OsString]) {
    #[cfg(target_os = "linux")]
    codex_utils_pty::init_spawn_helper(args.to_vec());
    match args.get(1).and_then(|arg| arg.to_str()) {
        Some(CODEX_ARG0_EXEC_HELPER_ARG1) => run_arg0_exec_helper_main(),
        Some(CODEX_FS_HELPER_ARG1) => run_fs_helper_main(),
        _ => (),
    }
}

/// Serve the exec-server on a loopback `listen` address until it fails.
/// Only a client presenting the token whose SHA-256 is `token_sha256` connects.
///
/// # Errors
/// Returns [`ExecServeError`] when the server cannot start or stops.
pub async fn serve(listen: SocketAddr, token_sha256: [u8; 32]) -> Result<(), ExecServeError> {
    let exe = std::env::current_exe().map_err(|_| ExecServeError::SelfExe)?;
    let options = ExecServerRuntimeOptions::new(exe, None).map_err(|_| ExecServeError::SelfExe)?;
    let auth = WebsocketAuthSettings {
        config: Some(WebsocketAuthConfig::CapabilityToken {
            source: WebsocketCapabilityTokenSource::TokenSha256 { token_sha256 },
        }),
    };
    run_main_with_telemetry(
        &format!("ws://{listen}"),
        options,
        ExecServerTelemetry::default(),
        HttpClientFactory::new(OutboundProxyPolicy::ReqwestDefault),
        RequestDispatchMode::Inline,
        auth,
    )
    .await
    .map_err(|_| ExecServeError::Serve)
}
