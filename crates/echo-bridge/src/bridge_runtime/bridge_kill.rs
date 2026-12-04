//! Durable cross-process control; inspection failures refuse work.
use crate::Error;
use std::{io::ErrorKind, path::Path};

pub(crate) fn inspect(path: &Path) -> Result<bool, Error> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() && metadata.len() == 0 => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Ok(_) | Err(_) => Err(Error::Control),
    }
}

pub(crate) fn mutate(path: &Path, enabled: bool) -> Result<(), Error> {
    let present = inspect(path)?;
    if enabled && !present {
        crate::bridge_private::directory(path.parent().ok_or(Error::Control)?).map_err(|_| Error::Control)?;
        let mut options = std::fs::OpenOptions::new();
        match crate::bridge_private::file(options.write(true).create_new(true)).open(path) {
            Ok(file) => file.sync_all().map_err(|_| Error::Control)?,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                inspect(path)?;
            }
            Err(_) => return Err(Error::Control),
        }
    } else if !enabled && present {
        match std::fs::remove_file(path) {
            Ok(()) => (),
            Err(error) if error.kind() == ErrorKind::NotFound => (),
            Err(_) => return Err(Error::Control),
        }
    }
    Ok(())
}
