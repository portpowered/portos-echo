//! The prebuilt bridge under another name in a T3 case's directory.

use std::{fs, io, path::Path};

/// Names the prebuilt bridge at `alias` by a hard link, copying only across filesystems. A copy
/// wrote the whole debug executable (about 780 MB) per case: four at once on a loaded runner
/// queued behind the disk's writeback, past nextest's timeout before the role started.
///
/// The link shares the inode with `target/debug/echo-bridge`, so a case that changes the file's
/// mode or contents needs its own copy instead.
pub(crate) fn stage_bridge(alias: &Path) {
    let bridge = env!("CARGO_BIN_EXE_echo-bridge");
    match fs::hard_link(bridge, alias) {
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => fs::copy(bridge, alias).map(drop),
        linked => linked,
    }
    .map_err(|error| format!("stage {bridge} as {}: {error}", alias.display()))
    .unwrap();
}
