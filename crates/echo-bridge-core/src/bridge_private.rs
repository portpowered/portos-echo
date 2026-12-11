//! Owner-only creation of the bridge's own state, whatever umask the launcher left.
//! A directory or file that already exists keeps the mode its operator chose.
use std::{
    fs::{DirBuilder, OpenOptions},
    path::Path,
};

/// Create `path` and any missing parents with mode 0700.
/// # Errors
/// The I/O failure of the creation.
pub fn directory(path: &Path) -> std::io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// A file these options create gets mode 0600.
pub fn file(options: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    options
}
