//! Child process settings that differ by host system.
use std::{ffi::OsString, process::Command};

/// A forward that Ctrl+C interrupted half way, or whose removal it did, would
/// stay behind.
pub(super) fn shield_forward(command: &mut tokio::process::Command, arguments: &[OsString]) {
    if arguments.first().is_some_and(|verb| verb == "forward") {
        shield(command.as_std_mut());
    }
}

/// Keep a terminal's Ctrl+C from the child.
pub(crate) fn shield(command: &mut Command) {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    #[cfg(windows)]
    {
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
        std::os::windows::process::CommandExt::creation_flags(command, CREATE_NEW_PROCESS_GROUP);
    }
}
