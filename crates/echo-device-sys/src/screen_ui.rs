//! The screen UI that draws the light band, the top grip and the words layer as
//! `SurfaceFlinger` layers: the vendored `src/ui` built as `libhmui.so`, with its
//! one-class loader dex. Both are embedded in this binary. Before the satellite
//! starts, the device role writes them to a folder of its own, checks their
//! SHA-256 against the embedded bytes and points the satellite's `screen.c` at
//! that folder, which then runs
//! `CLASSPATH=<dir>/screen.dex app_process / Screen <dir>/libhmui.so`.

use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
};

use sha2::{Digest as _, Sha256};

/// The folder the device role extracts the screen UI into. It is the device
/// role's own (uid `system`, mode 0700); `app_process` runs as the same user.
pub const DIR: &str = "/data/misc/portos-echo-screen";
/// The satellite's home app setting, read by the screen UI.
pub const HOME_PACKAGE: &str = "org.portos.echoscreen";

pub const LIBRARY: &str = "libhmui.so";
pub const LOADER: &str = "screen.dex";

#[cfg(target_os = "android")]
pub const FILES: [(&str, &[u8]); 2] = [
    (LIBRARY, include_bytes!(concat!(env!("OUT_DIR"), "/libhmui.so"))),
    (LOADER, include_bytes!(concat!(env!("OUT_DIR"), "/screen/classes.dex"))),
];

/// Writes every file into `dir` unless an identical copy is already there,
/// then reads each one back and compares its SHA-256 with the embedded bytes.
/// Returns the digests in the order of `files`.
///
/// # Errors
/// Fails when the folder or a file is not this user's own regular entry, when
/// a write fails, or when a digest read back differs from the embedded one.
pub fn extract(dir: &Path, files: &[(&str, &[u8])]) -> io::Result<Vec<String>> {
    owned_directory(dir)?;
    let mut digests = Vec::with_capacity(files.len());
    for (name, bytes) in files {
        let path = dir.join(name);
        let wanted = sha256(bytes);
        if file_digest(&path)?.as_deref() != Some(wanted.as_str()) {
            write(dir, name, bytes)?;
        }
        if file_digest(&path)?.as_deref() != Some(wanted.as_str()) {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!("{name}: digest differs after extraction"),
            ));
        }
        digests.push(wanted);
    }
    Ok(digests)
}

/// Names the home app for the screen UI when the satellite's state has none,
/// so the UI brings back the Port OS screen rather than its own face.
///
/// # Errors
/// Fails when the state folder cannot be created or the setting written.
pub fn default_home(state: &Path, package: &str) -> io::Result<bool> {
    let path = state.join("screen_home");
    match fs::symlink_metadata(&path) {
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    match DirBuilder::new().mode(0o700).create(state) {
        Ok(()) => (),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error),
    }
    let temp = state.join(".screen_home.new");
    remove(&temp)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&temp)?;
    file.write_all(format!("{package}\n").as_bytes())?;
    file.sync_all()?;
    fs::rename(&temp, &path)?;
    Ok(true)
}

fn owned_directory(dir: &Path) -> io::Result<()> {
    match DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => (),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error),
    }
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.uid() != owner() || meta.mode() & 0o022 != 0 {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "screen UI folder is not this user's own",
        ));
    }
    Ok(())
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let temp = dir.join(format!(".{name}.new"));
    remove(&temp)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&temp, dir.join(name))?;
    File::open(dir)?.sync_all()
}

fn file_digest(path: &Path) -> io::Result<Option<String>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !meta.is_file() || meta.nlink() != 1 || meta.uid() != owner() {
        // Replaced below by a fresh file of our own.
        return Ok(None);
    }
    let mut hasher = Sha256::new();
    let mut file = File::open(path)?;
    let mut buffer = [0; 8192];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(Some(hex(&hasher.finalize())))
}

fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::with_capacity(64), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn owner() -> u32 {
    crate::listener::uid()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("echo-screen-ui-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn extracts_checks_and_repairs_the_embedded_files() {
        let root = scratch("extract");
        fs::create_dir_all(&root).unwrap();
        let dir = root.join("ui");
        let files: [(&str, &[u8]); 2] = [("libhmui.so", b"library"), ("screen.dex", b"dex")];
        let digests = extract(&dir, &files).unwrap();
        assert_eq!(digests[0], sha256(b"library"));
        assert_eq!(fs::read(dir.join("screen.dex")).unwrap(), b"dex");
        let mode = fs::metadata(&dir).unwrap().mode() & 0o777;
        assert_eq!(mode, 0o700);

        fs::write(dir.join("libhmui.so"), b"tampered").unwrap();
        extract(&dir, &files).unwrap();
        assert_eq!(fs::read(dir.join("libhmui.so")).unwrap(), b"library");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn replaces_a_link_with_a_file_of_its_own() {
        let root = scratch("link");
        let dir = root.join("ui");
        fs::create_dir_all(&dir).unwrap();
        fs::write(root.join("elsewhere"), b"other").unwrap();
        std::os::unix::fs::symlink(root.join("elsewhere"), dir.join("screen.dex")).unwrap();
        fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        extract(&dir, &[("screen.dex", b"dex")]).unwrap();
        assert!(fs::symlink_metadata(dir.join("screen.dex")).unwrap().is_file());
        assert_eq!(fs::read(root.join("elsewhere")).unwrap(), b"other");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn writes_the_home_app_only_when_none_is_chosen() {
        let state = scratch("home");
        assert!(default_home(&state, HOME_PACKAGE).unwrap());
        assert_eq!(
            fs::read_to_string(state.join("screen_home")).unwrap(),
            "org.portos.echoscreen\n"
        );
        fs::write(state.join("screen_home"), "other\n").unwrap();
        assert!(!default_home(&state, HOME_PACKAGE).unwrap());
        assert_eq!(fs::read_to_string(state.join("screen_home")).unwrap(), "other\n");
        fs::remove_dir_all(&state).unwrap();
    }
}
