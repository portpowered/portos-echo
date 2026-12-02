use super::SettingsError;
use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stage {
    Create,
    Write,
    FileSync,
    Rename,
    DirectorySync,
}

struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Create beside the destination, sync bytes, rename once, then sync directory.
/// The guard owns only a successfully created new file, never a collision.
pub(super) fn replace(
    directory: &Path,
    filename: &str,
    bytes: &[u8],
    check: impl FnMut(Stage) -> std::io::Result<()>,
) -> Result<(), SettingsError> {
    replace_with_confirmation(directory, filename, bytes, false, check)
}

pub(super) fn replace_with_confirmation(
    directory: &Path,
    filename: &str,
    bytes: &[u8],
    confirm: bool,
    mut check: impl FnMut(Stage) -> std::io::Result<()>,
) -> Result<(), SettingsError> {
    let parent = File::open(directory).map_err(|_| SettingsError::Persistence)?;
    let path = directory.join(format!(
        ".screen-save-{}-{}",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    check(Stage::Create).map_err(|_| SettingsError::Persistence)?;
    let mut file = crate::bridge_private::file(OpenOptions::new().write(true).create_new(true))
        .open(&path)
        .map_err(|_| SettingsError::Persistence)?;
    let temporary = Temporary(path);
    let target = directory.join(filename);
    let before_rename = (|| -> std::io::Result<()> {
        check(Stage::Write)?;
        file.write_all(bytes)?;
        check(Stage::FileSync)?;
        file.sync_all()?;
        check(Stage::Rename)?;
        std::fs::rename(&temporary.0, &target)
    })();
    before_rename.map_err(|_| SettingsError::Persistence)?;
    let synced = check(Stage::DirectorySync).and_then(|()| parent.sync_all());
    if synced.is_ok() || (confirm && confirms(&file, &target, &parent)) {
        return Ok(());
    }
    Err(SettingsError::Durability)
}

// Retry the directory sync only while the exact replacement is still there.
#[cfg(unix)]
fn confirms(file: &File, target: &Path, parent: &File) -> bool {
    use std::os::unix::fs::MetadataExt;
    let (Ok(written), Ok(current)) = (file.metadata(), std::fs::symlink_metadata(target)) else {
        return false;
    };
    written.dev() == current.dev() && written.ino() == current.ino() && parent.sync_all().is_ok()
}

#[cfg(not(unix))]
fn confirms(_: &File, _: &Path, _: &File) -> bool {
    false
}
