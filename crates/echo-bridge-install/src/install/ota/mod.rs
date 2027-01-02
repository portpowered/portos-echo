//! One bounded, local channel to the existing A2 installer. No network,
//! shell command, path, signing key or credential supplied by the caller.
mod archive;

use super::{android, files::Files, transaction::lifecycle};
use echo_boot::{Result, Role, layout};
use echo_screen_server::ota::{self, METADATA_LIMIT, Release, SOCKET};
use rustix::{fs::statvfs, net::sockopt::socket_peercred};
use std::{
    fs::{self, Permissions},
    io::{Read, Write},
    os::unix::{
        fs::{FileTypeExt, PermissionsExt, chown},
        net::{UnixListener, UnixStream},
    },
    path::Path,
    time::Duration,
};

/// The boot firewall holds its singleton lock before calling this. No worker
/// is started for a development build without a pinned release identity.
pub(crate) fn start() {
    if cfg!(target_os = "android") && ota::provisioned() {
        let _ = std::thread::Builder::new().name("echo-update".into()).spawn(serve);
    }
}

fn serve() -> Result<()> {
    let files = Files {
        root: Path::new("/"),
        root_uid: 0,
        set_owner: android::set_owner,
    };
    files.protected(Path::new(layout::ROOT))?;
    files.protected(&Path::new(layout::ROOT).join(layout::BIN))?;
    let identity = Role::Core.identity();
    let listener = bind(Path::new(SOCKET), identity.uid, identity.effective_gid)?;
    for incoming in listener.incoming() {
        let Ok(mut socket) = incoming else {
            return Err("accept update socket");
        };
        if !socket_peercred(&socket).is_ok_and(|cred| cred.uid.as_raw() == identity.uid) {
            continue;
        }
        let _ = socket.set_read_timeout(Some(Duration::from_secs(35)));
        let _ = socket.set_write_timeout(Some(Duration::from_secs(5)));
        if let Err(reason) = handle(&files, &mut socket) {
            let _ = refuse(&mut socket, reason);
        }
    }
    Ok(())
}

fn bind(path: &Path, uid: u32, gid: u32) -> Result<UnixListener> {
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_socket()) {
        fs::remove_file(path).map_err(|_| "clear retired update socket")?;
    }
    let socket = UnixListener::bind(path).map_err(|_| "bind update socket")?;
    fs::set_permissions(path, Permissions::from_mode(0o600)).map_err(|_| "protect update socket")?;
    chown(path, Some(uid), Some(gid)).map_err(|_| "set update socket owner")?;
    Ok(socket)
}

fn handle(files: &Files<'_>, socket: &mut UnixStream) -> Result<()> {
    let status = lifecycle::screen_status(files)?;
    let info = serde_json::to_vec(&status).map_err(|_| "install")?;
    let size = u16::try_from(info.len()).map_err(|_| "install")?;
    socket
        .write_all(&size.to_be_bytes())
        .and_then(|()| socket.write_all(&info))
        .map_err(|_| "install")?;
    let Some(release) = request(&mut *socket)? else {
        return Ok(());
    };
    if matches!(status.phase.as_str(), "restarting" | "rolled_back") {
        return Err("busy");
    }
    if !release.newer_than(status.installed.as_deref().ok_or("incompatible")?)? {
        return Err("version_changed");
    }
    let base = files.path("/data/local");
    files.protected(&base)?;
    let space = statvfs(&base).map_err(|_| "no_space")?;
    if space.f_bavail.saturating_mul(space.f_frsize) < release.bytes + archive::STAGE_SPACE {
        return Err("no_space");
    }
    let stage = tempfile::Builder::new()
        .prefix(".echo-update-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(base)
        .map_err(|_| "no_space")?;
    socket.write_all(&[0]).map_err(|_| "download")?;
    archive::receive(files, stage.path(), &mut *socket, &release)?;
    socket.write_all(&[0]).map_err(|_| "install")?;
    let mut system = android::Android::open(android::model::Boards::AndUntested)?;
    lifecycle::from_screen(files, &mut system, stage.path().to_str().ok_or("install")?, &release)?;
    drop(stage);
    // The core is parked during slot exchange. Its old connection can be
    // gone by now. The new core reads the selected slot from the journal.
    let _ = socket.write_all(&[0]);
    // Last operation: this service runs the writer being replaced.
    system.restart("portos_echo_fw")
}

fn request(mut input: impl Read) -> Result<Option<Release>> {
    let mut size = [0_u8; 2];
    if input.read(&mut size[..1]).map_err(|_| "download")? == 0 {
        return Ok(None);
    }
    input.read_exact(&mut size[1..]).map_err(|_| "download")?;
    let size = usize::from(u16::from_be_bytes(size));
    if size == 0 || size > METADATA_LIMIT {
        return Err("signature");
    }
    let mut bytes = vec![0; size];
    input.read_exact(&mut bytes).map_err(|_| "download")?;
    Release::verified(&bytes).map(Some)
}

fn refuse(mut output: impl Write, reason: &str) -> Result<()> {
    let reason = match reason {
        "busy" | "no_space" | "signature" | "checksum" | "restart" | "incompatible" | "version_changed" => reason,
        "incompatible screen APK signer"
        | "release changes shared A2 assets; a verified previous slot requires compatible assets" => "incompatible",
        _ => "install",
    };
    let size = u8::try_from(reason.len()).map_err(|_| "install")?;
    output
        .write_all(&[size])
        .and_then(|()| output.write_all(reason.as_bytes()))
        .map_err(|_| "install")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_probe_is_inert_and_invalid_lengths_stop_before_staging() {
        assert_eq!(request(&[][..]), Ok(None));
        assert_eq!(request(&[0, 0][..]), Err("signature"));
        assert_eq!(request(&[255, 255][..]), Err("signature"));
        assert_eq!(request(&[0, 10, 1][..]), Err("download"));
        let mut output = Vec::new();
        refuse(&mut output, "private installer detail").unwrap();
        assert_eq!(output, b"\x07install");
    }

    #[test]
    fn only_a_stale_socket_can_be_replaced() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("update");
        fs::write(&path, "keep").unwrap();
        assert!(bind(&path, 0, 0).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"keep");
    }
}
