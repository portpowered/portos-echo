//! The bottom layer of the echo-bridge binary: its error type, loopback addresses, the clock it
//! tells the model, the health endpoint, owner-only state files, the kill marker, Wi-Fi setup and
//! local media (ADR 0056). It never depends on `echo-bridge`.
pub mod address;
pub mod bridge_audio;
pub mod bridge_health;
pub mod bridge_kill;
pub mod bridge_private;
pub mod bridge_time;
#[doc(hidden)]
pub mod device_wifi;
pub mod media;
pub mod utc;

/// Fixed diagnostics never contain input, credentials, audio or provider bodies.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("invalid input")]
    Input,
    #[error("{0}")]
    Prompt(&'static str),
    #[error("{0}")]
    PromptConfig(String),
    #[error("codex.home: required for Codex runtime")]
    CodexHomeRequired,
    #[error("codex.home: private ownership unavailable")]
    CodexHome,
    #[error("codex.ca_file: unavailable")]
    CodexCaFile,
    #[error("use signin with the configured Codex home")]
    CodexImport,
    #[error("codex.exec.token_file: unavailable")]
    CodexExecToken,
    #[error("authorization")]
    Authorization,
    #[error("audio")]
    Audio,
    #[error("wyoming")]
    Wyoming,
    #[error("unavailable")]
    Unavailable,
    #[error("deadline")]
    Deadline,
    /// The model finished no reply inside the response window. Ends that run only.
    #[error("no response")]
    NoResponse,
    /// Delegated work still owed a reply at the run's waiting ceiling.
    #[error("session waiting ceiling reached")]
    SessionCeiling,
    #[error("decode")]
    Decode,
    #[error("trace")]
    Trace,
    #[error("health")]
    Health,
    #[error("screen")]
    Screen,
    #[error("control")]
    Control,
    #[error("{0}")]
    Mcp(echo_mcp_auth::AuthError),
    /// A refused or failed `state` command, with a fixed message.
    #[error("{0}")]
    State(&'static str),
}

impl From<echo_audio::AudioError> for Error {
    fn from(_: echo_audio::AudioError) -> Self {
        Self::Audio
    }
}
impl From<echo_link::Error> for Error {
    fn from(error: echo_link::Error) -> Self {
        match error {
            echo_link::Error::Timeout => Self::Deadline,
            _ => Self::Wyoming,
        }
    }
}
