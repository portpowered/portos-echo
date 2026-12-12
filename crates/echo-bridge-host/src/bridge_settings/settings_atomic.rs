use super::SettingsError;
use crate::bridge_state::store_io;
use std::{fs::File, path::Path};

pub(super) use store_io::Stage;

/// Replace `filename` in an existing `directory` with owner-only bytes through
/// [`store_io::write_atomic_staged`], then sync the directory.
pub(super) fn replace(
    directory: &Path,
    filename: &str,
    bytes: &[u8],
    check: impl FnMut(Stage) -> std::io::Result<()>,
) -> Result<(), SettingsError> {
    replace_with_confirmation(directory, filename, bytes, false, check)
}

/// A failure before the rename keeps the previous file (`Persistence`); a
/// failed directory sync after it is `Durability` unless `confirm` finds the
/// exact replacement still in place and a retried sync succeeds.
pub(super) fn replace_with_confirmation(
    directory: &Path,
    filename: &str,
    bytes: &[u8],
    confirm: bool,
    mut check: impl FnMut(Stage) -> std::io::Result<()>,
) -> Result<(), SettingsError> {
    let parent = File::open(directory).map_err(|_| SettingsError::Persistence)?;
    let target = directory.join(filename);
    let file =
        store_io::write_atomic_staged(&target, bytes, 0o600, &mut check).map_err(|_| SettingsError::Persistence)?;
    let synced = check(Stage::DirectorySync).and_then(|()| parent.sync_all());
    if synced.is_ok() || (confirm && confirms(&file, &target, &parent)) {
        return Ok(());
    }
    Err(SettingsError::Durability)
}

// Retry the directory sync only while the exact replacement is still there.
fn confirms(file: &File, target: &Path, parent: &File) -> bool {
    use std::os::unix::fs::MetadataExt;
    let (Ok(written), Ok(current)) = (file.metadata(), std::fs::symlink_metadata(target)) else {
        return false;
    };
    written.dev() == current.dev() && written.ino() == current.ino() && parent.sync_all().is_ok()
}
