use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

pub(super) struct Files {
    paths: [PathBuf; 3],
    cap: u64,
    active: Option<Active>,
}

impl Files {
    pub(super) fn open(path: &Path, cap: u64) -> io::Result<Self> {
        let mut files = Self {
            paths: [path.to_owned(), archive(path, ".1"), archive(path, ".2")],
            cap,
            active: None,
        };
        files.reconcile()?;
        Ok(files)
    }

    pub(super) fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        let length = bytes.len() as u64;
        if length > self.cap {
            return Err(io::Error::other("trace row exceeds file cap"));
        }
        if self.active.is_none() {
            self.reconcile()?;
        }
        let mut active = self.take_active()?;
        if length > self.cap - active.len {
            drop(active);
            active = self.rotate()?;
        }
        active.append(bytes, |file, row| file.write_all(row).and_then(|()| file.flush()))?;
        self.active = Some(active);
        Ok(())
    }

    fn take_active(&mut self) -> io::Result<Active> {
        self.active
            .take()
            .ok_or_else(|| io::Error::other("missing active trace"))
    }

    fn reconcile(&mut self) -> io::Result<()> {
        let [active, recent, older] = &self.paths;
        let [active_stat, recent_stat, older_stat] = self.inspect()?;
        // Check the entire family before changing any file.
        for (path, stat) in [(older, older_stat), (recent, recent_stat)] {
            reconcile(path, stat, self.cap)?;
        }
        self.active = Some(match reconcile(active, active_stat, self.cap)? {
            Some(file) => file,
            None => create(active)?,
        });
        Ok(())
    }

    fn inspect(&self) -> io::Result<[Option<Metadata>; 3]> {
        let [active, recent, older] = &self.paths;
        Ok([inspect(active)?, inspect(recent)?, inspect(older)?])
    }

    fn rotate(&self) -> io::Result<Active> {
        let [active, recent, older] = &self.paths;
        let [_, recent_stat, _] = self.inspect()?;
        if recent_stat.is_some() {
            fs::rename(recent, older)?;
        }
        fs::rename(active, recent)?;
        create(active)
    }
}

struct Active {
    file: File,
    len: u64,
}

impl Active {
    fn append(&mut self, bytes: &[u8], write: impl FnOnce(&mut File, &[u8]) -> io::Result<()>) -> io::Result<()> {
        if let Err(error) = write(&mut self.file, bytes) {
            // A write may have emitted a prefix. Reconciliation on the next receipt
            // also repairs an incomplete tail if this rollback itself fails.
            self.file.set_len(self.len)?;
            return Err(error);
        }
        self.len += bytes.len() as u64;
        Ok(())
    }
}

fn archive(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn inspect(path: &Path) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(stat) => {
            validate(&stat)?;
            Ok(Some(stat))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn validate(stat: &Metadata) -> io::Result<()> {
    if !stat.is_file() {
        return Err(io::Error::other("invalid trace file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if stat.nlink() != 1 {
            return Err(io::Error::other("shared trace file"));
        }
    }
    Ok(())
}

fn create(path: &Path) -> io::Result<Active> {
    let mut options = OpenOptions::new();
    options.append(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path)?;
    #[cfg(unix)]
    restrict_permissions(&file, &file.metadata()?)?;
    Ok(Active { file, len: 0 })
}

#[cfg(unix)]
fn restrict_permissions(file: &File, stat: &Metadata) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    if stat.mode() & 0o7777 != 0o600 {
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn reconcile(path: &Path, stat: Option<Metadata>, cap: u64) -> io::Result<Option<Active>> {
    let Some(stat) = stat else { return Ok(None) };
    if stat.len() > cap {
        fs::remove_file(path)?;
        return Ok(None);
    }
    let mut file = OpenOptions::new().read(true).append(true).open(path)?;
    let opened = file.metadata()?;
    validate(&opened)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (stat.dev(), stat.ino()) != (opened.dev(), opened.ino()) {
            return Err(io::Error::other("trace file changed during open"));
        }
        restrict_permissions(&file, &opened)?;
    }
    let len = complete_len(&mut file, opened.len())?;
    if len != opened.len() {
        file.set_len(len)?;
    }
    Ok(Some(Active { file, len }))
}

fn complete_len(file: &mut File, mut end: u64) -> io::Result<u64> {
    let mut buffer = [0; 8192];
    while end != 0 {
        let count = usize::try_from(end).unwrap_or(usize::MAX).min(buffer.len());
        let start = end - count as u64;
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut buffer[..count])?;
        if let Some(index) = buffer[..count].iter().rposition(|&byte| byte == b'\n') {
            return Ok(start + index as u64 + 1);
        }
        end = start;
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_write_rolls_back_before_retry() {
        let path = std::env::temp_dir().join(format!("echo-trace-short-write-{}", std::process::id()));
        let mut active = create(&path).unwrap();
        let result = (|| {
            active.append(b"{}\n", |file, row| file.write_all(row))?;
            let error = active.append(b"[1]\n", |file, row| {
                file.write_all(&row[..2])?;
                Err(io::Error::other("interrupted row"))
            });
            let failed = fs::read(&path)?;
            active.append(b"[1]\n", |file, row| file.write_all(row))?;
            Ok::<_, io::Error>((error, failed, fs::read(&path)?))
        })();
        drop(active);
        fs::remove_file(path).unwrap();
        let (error, failed, retried) = result.unwrap();
        assert_eq!(error.unwrap_err().to_string(), "interrupted row");
        assert_eq!(failed, b"{}\n");
        assert_eq!(retried, b"{}\n[1]\n");
    }
}
