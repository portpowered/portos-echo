//! Writer-based operator commands hosted by `echo-bridge`'s Codex owner.
//! Account commands run over the Codex app-server (`signin_codex`); `api_key` is the one
//! API-key rule shared with every writer of the credential file. The host owns argv parsing,
//! exit codes, traces and the kill switch.
pub mod signin_codex;
mod signin_commands;
pub use signin_commands::api_key;

use std::path::PathBuf;

pub enum OperatorCommand {
    Signin { browser: bool },
    Signout,
    ImportCodex { path: PathBuf },
    Status,
    KillSwitch { enabled: bool },
}

/// Fixed categories only; underlying output/path/body errors are discarded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SigninError {
    #[error("command output failed")]
    Output,
    #[error("invalid credential file")]
    CredentialFile,
}
