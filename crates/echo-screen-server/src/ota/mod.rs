//! Paired, opt-in OTA. The core owns HTTPS. Only the installed A2 service can
//! stage verified bytes, rotate slots and restart the bridge.
mod signed;
#[cfg(unix)]
mod transfer;
use crate::screen_updates::{Command, Status};
pub use signed::{METADATA_LIMIT, Release};

pub const SOCKET: &str = "/data/local/echo/bin/.update.sock";
pub(crate) const INDEX: &str = "https://github.com/portpowered/portos-echo/releases/latest/download/echo-update.json";

/// Missing trust material leaves unprovisioned developer builds read-only.
#[must_use]
pub fn provisioned() -> bool {
    option_env!("ECHO_OTA_PUBLIC_KEY").is_some_and(|s| !s.is_empty())
}

fn unsupported() -> Status {
    Status {
        phase: "unsupported".into(),
        installed: option_env!("ECHO_RELEASE_VERSION").map(String::from),
        available: None,
        bytes: None,
        error: Some("unsupported".into()),
    }
}

/// Status is read-only. Check and install return an acknowledgement immediately.
pub async fn exchange(command: Command) -> Status {
    #[cfg(unix)]
    if provisioned() {
        return transfer::exchange(command).await;
    }
    let _ = command;
    unsupported()
}
