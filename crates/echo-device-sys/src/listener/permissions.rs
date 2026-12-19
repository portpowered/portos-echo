//! Filesystem permissions for the unchanged Android launch identities.

#![expect(unsafe_code, reason = "POSIX identity and pre-thread umask calls")]

#[cfg(any(target_os = "android", test))]
use std::ffi::{c_int, c_ulong};
use std::{ffi::c_uint, fs::Metadata, io, path::Path};

unsafe extern "C" {
    fn getuid() -> c_uint;
    fn umask(mask: c_uint) -> c_uint;
}

pub(super) fn uid() -> u32 {
    // SAFETY: getuid has no inputs and does not change process state.
    unsafe { getuid() }
}

pub(super) struct SocketMask(c_uint);

impl SocketMask {
    pub(super) fn new() -> Self {
        // SAFETY: The generated entry calls this before any Rust or native workers start.
        Self(unsafe { umask(0o117) })
    }
}

impl Drop for SocketMask {
    fn drop(&mut self) {
        // SAFETY: This restores the launch mask before any workers start.
        unsafe { umask(self.0) };
    }
}

#[cfg(not(target_os = "android"))]
pub(super) fn with_socket_group<T>(_path: &Path, bind: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    bind()
}

pub(super) fn verify_socket(path: &Path, metadata: &Metadata) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let expected = !managed(path) || (metadata.uid() == SYSTEM && metadata.gid() == BRIDGE_GROUP);
    if expected && metadata.mode() & 0o777 == 0o660 {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "unexpected Wyoming socket ownership or mode",
    ))
}

const SYSTEM: u32 = 1000;
const BRIDGE_GROUP: u32 = 3990;

fn managed(path: &Path) -> bool {
    cfg!(target_os = "android")
        && [crate::WYOMING_SOCKET, crate::WIFI_SOCKET]
            .iter()
            .any(|p| path == Path::new(p))
}

#[cfg(target_os = "android")]
unsafe extern "C" {
    fn getegid() -> c_uint;
    fn setegid(gid: c_uint) -> std::ffi::c_int;
}

#[cfg(target_os = "android")]
pub(super) fn with_socket_group<T>(path: &Path, bind: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    if !managed(path) {
        return bind();
    }
    // runas leaves 3990 as the real gid and system as effective and saved.
    // Restrict the temporary effective gid to socket creation, before any
    // native audio calls, which require the unchanged effective group.
    keep_death_signal(|| {
        // SAFETY: These calls operate on the single startup thread's credentials.
        let original = unsafe { getegid() };
        set_group(BRIDGE_GROUP)?;
        let result = prepare_directory(path).and_then(|()| bind());
        set_group(original)?;
        result
    })
}

#[cfg(any(target_os = "android", test))]
unsafe extern "C" {
    fn prctl(option: c_int, ...) -> c_int;
    fn getppid() -> c_int;
    fn getpid() -> c_int;
    fn kill(pid: c_int, signal: c_int) -> c_int;
}

#[cfg(any(target_os = "android", test))]
const PR_SET_PDEATHSIG: c_int = 1;
#[cfg(any(target_os = "android", test))]
const PR_GET_PDEATHSIG: c_int = 2;

/// The kernel clears the calling thread's parent-death signal whenever its
/// effective group changes. Boot's device role arms that signal so the
/// satellite dies with its supervisor (ADR 0039); the socket group switch
/// cleared it, and a killed supervisor left the satellite running with its
/// Wyoming socket held. This sets it again after `change`, and sends it at once
/// when the parent exited meanwhile, as the kernel would have.
#[cfg(any(target_os = "android", test))]
fn keep_death_signal<T>(change: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let mut signal: c_int = 0;
    // SAFETY: PR_GET_PDEATHSIG writes one int through the valid pointer.
    if unsafe { prctl(PR_GET_PDEATHSIG, &raw mut signal) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: getppid has no inputs and does not change process state.
    let parent = unsafe { getppid() };
    let result = change();
    if let Ok(armed @ 1..) = c_ulong::try_from(signal) {
        // SAFETY: PR_SET_PDEATHSIG takes the signal number as its one argument.
        if unsafe { prctl(PR_SET_PDEATHSIG, armed) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: getppid and getpid have no inputs; kill sends this process
        // the signal its parent's exit would have sent.
        unsafe {
            if getppid() != parent {
                kill(getpid(), signal);
            }
        }
    }
    result
}

#[cfg(target_os = "android")]
fn set_group(gid: u32) -> io::Result<()> {
    // SAFETY: gid is one of the launcher's real/effective/saved groups.
    if unsafe { setegid(gid) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "android")]
fn prepare_directory(path: &Path) -> io::Result<()> {
    use std::{
        fs::{self, DirBuilder, Permissions},
        os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    };
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let created = match DirBuilder::new().mode(0o700).create(parent) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
        Err(error) => return Err(error),
    };
    let metadata = fs::symlink_metadata(parent)?;
    if !metadata.is_dir() || metadata.uid() != SYSTEM || metadata.gid() != BRIDGE_GROUP {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unexpected Wyoming directory owner or type",
        ));
    }
    if created {
        fs::set_permissions(parent, Permissions::from_mode(0o750))?;
    } else if metadata.mode() & 0o7777 != 0o750 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unexpected Wyoming directory mode",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{PR_GET_PDEATHSIG, PR_SET_PDEATHSIG, c_int, c_ulong, keep_death_signal, prctl};

    fn death_signal() -> c_int {
        let mut signal = -1;
        // SAFETY: PR_GET_PDEATHSIG writes one int through the valid pointer.
        assert_eq!(unsafe { prctl(PR_GET_PDEATHSIG, &raw mut signal) }, 0);
        signal
    }

    fn set_death_signal(signal: c_ulong) {
        // SAFETY: PR_SET_PDEATHSIG takes the signal number as its one argument.
        assert_eq!(unsafe { prctl(PR_SET_PDEATHSIG, signal) }, 0);
    }

    /// The socket group switch clears the signal as the kernel does on an
    /// effective group change; it is armed again afterwards. On a thread of its
    /// own (the signal is per thread), with SIGWINCH, which is ignored by default.
    #[test]
    fn socket_group_switch_keeps_the_parent_death_signal() {
        const SIGWINCH: c_ulong = 28;
        let kept = std::thread::spawn(|| {
            set_death_signal(SIGWINCH);
            let cleared = keep_death_signal(|| {
                set_death_signal(0);
                Ok(death_signal())
            });
            (cleared.ok(), death_signal())
        })
        .join()
        .ok();
        assert_eq!(kept, Some((Some(0), 28)));
    }
}
