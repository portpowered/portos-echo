use std::{
    fs::{self, DirBuilder, Permissions},
    io::{ErrorKind, Write},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoreError;

pub trait Store {
    /// # Errors
    /// The published bytes cannot be read.
    fn read(&self) -> Result<Option<Vec<u8>>, StoreError>;

    /// # Errors
    /// The bytes could not be published. The previous complete snapshot is retained.
    fn write(&self, bytes: &[u8]) -> Result<(), StoreError>;
}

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
