//! The durable entries' file: `cron/wakes.json` under the bridge's private directory.
//!
//! For binary rollback, stop the bridge, back up `wakes.json` privately, and publish a compatible copy.
//! A release before claim support needs each entry's `claim` removed, preserving its saved deadline.
//! A release before reminder revisions also needs `next_id` and each entry's `revision` removed and requires `armed_at` to
//! precede `next_due`. For an edited row that fails this check, set its arming time to just before
//! its deadline in the rollback copy. Keep the original for recovery and reset client cursors and
//! revisions on rollback. Replace the copy atomically, keeping mode 0600, before starting the old binary.
use portos_cron::{Store, StoreError};
use std::{
    fs::{self, DirBuilder, Permissions},
    io::{ErrorKind, Write},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
};

pub struct FileStore {
    directory: PathBuf,
}

impl FileStore {
    #[must_use]
    pub fn new(private: &Path) -> Self {
        Self {
            directory: private.join("cron"),
        }
    }
}

impl Store for FileStore {
    fn read(&self) -> Result<Option<Vec<u8>>, StoreError> {
        match fs::read(self.directory.join("wakes.json")) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(_) => Err(StoreError),
        }
    }

    fn write(&self, bytes: &[u8]) -> Result<(), StoreError> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.directory)
            .map_err(|_| StoreError)?;
        let mut temporary = tempfile::NamedTempFile::new_in(&self.directory).map_err(|_| StoreError)?;
        temporary
            .as_file()
            .set_permissions(Permissions::from_mode(0o600))
            .map_err(|_| StoreError)?;
        temporary.write_all(bytes).map_err(|_| StoreError)?;
        temporary.as_file().sync_all().map_err(|_| StoreError)?;
        temporary
            .persist(self.directory.join("wakes.json"))
            .map_err(|_| StoreError)?;
        Ok(())
    }
}
