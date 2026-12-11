//! Private, read-only screen publication of committed local media.
use rustix::{
    fd::OwnedFd,
    fs::{self, AtFlags, CWD, Mode, OFlags},
    io::Errno,
};
use std::{
    fs::{File, FileTimes},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime},
};
use tokio::time::{Instant, MissedTickBehavior, interval_at};

const DIRECTORIES: [&str; 2] = ["photos", "images"];
const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const READ: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);
const PRIVATE_FILE: Mode = Mode::RUSR.union(Mode::WUSR);
const CAPACITY: u64 = 64 * 1024 * 1024;
const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
static STAGING: AtomicU64 = AtomicU64::new(0);
const SWEEP_PERIOD: Duration = Duration::from_secs(60);

type Timestamp = SystemTime;
type MediaError = io::Error;

#[derive(Clone)]
pub(crate) struct MediaFiles {
    home: PathBuf,
}

pub(crate) struct MediaPath {
    pub file: PathBuf,
    pub url: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct SweepReport {
    removed: usize,
    bytes: u64,
}

impl MediaFiles {
    pub(crate) fn new(home: &Path) -> Self {
        Self { home: home.into() }
    }

    pub(crate) fn save_photo(&self, jpeg: &[u8], at: Timestamp) -> Result<MediaPath, MediaError> {
        let time = crate::bridge_voice::endpoint_timestamp(at)
            .map_err(io::Error::other)?
            .replace(['-', ':'], "");
        let dir = self.directory("photos", true)?;
        let mut stage = Staged::new(&dir)?;
        stage.file.write_all(jpeg)?;
        stage.file.set_times(FileTimes::new().set_modified(at))?;
        stage.file.sync_all()?;
        for suffix in 0..=u16::MAX {
            let name = format!("p-{time}-{suffix:04x}.jpg");
            match stage.commit(&name) {
                Ok(()) => return Ok(self.path("photos", &name)),
                Err(Errno::EXIST) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Task 11 copies generated images through this store seam")
    )]
    pub(crate) fn save_image(&self, from: &Path) -> Result<MediaPath, MediaError> {
        let name = from
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| permitted("images", name))
            .ok_or(io::ErrorKind::InvalidInput)?;
        let source = regular(File::from(fs::open(from, READ, Mode::empty())?))?;
        let dir = self.directory("images", true)?;
        let mut stage = Staged::new(&dir)?;
        let copied = io::copy(&mut source.take(CAPACITY + 1), &mut stage.file)?;
        if copied > CAPACITY {
            return Err(io::ErrorKind::InvalidData.into());
        }
        stage
            .file
            .set_times(FileTimes::new().set_modified(crate::bridge_time::now()))?;
        stage.file.sync_all()?;
        stage.commit(name)?;
        Ok(self.path("images", name))
    }

    pub(crate) fn resolve(&self, url_path: &str) -> Option<PathBuf> {
        let (dir, name) = parts(url_path)?;
        self.open(dir, name).ok()?;
        let path = self.path(dir, name).file;
        let home = self.home.canonicalize().ok()?;
        let canonical = path.canonicalize().ok()?;
        (canonical == home.join("media").join(dir).join(name)).then_some(canonical)
    }

    pub(crate) fn sweep(&self, now: Timestamp) -> SweepReport {
        let roots = DIRECTORIES.map(|dir| self.directory(dir, false).ok());
        let mut files: Vec<_> = DIRECTORIES
            .iter()
            .zip(&roots)
            .filter_map(|(name, root)| Some((*name, root.as_ref()?)))
            .flat_map(|(name, root)| inventory(name, root))
            .collect();
        files.sort_unstable_by(|a, b| (a.modified, a.dir, &a.name).cmp(&(b.modified, b.dir, &b.name)));
        let mut report = SweepReport {
            bytes: files.iter().fold(0u64, |total, file| total.saturating_add(file.bytes)),
            ..SweepReport::default()
        };
        for file in files {
            let expired = now.duration_since(file.modified).is_ok_and(|age| age > MAX_AGE);
            if (expired || report.bytes > CAPACITY) && fs::unlinkat(file.root, file.name, AtFlags::empty()).is_ok() {
                report.bytes = report.bytes.saturating_sub(file.bytes);
                report.removed += 1;
            }
        }
        report
    }

    fn path(&self, dir: &str, name: &str) -> MediaPath {
        MediaPath {
            file: self.home.join("media").join(dir).join(name),
            url: format!("/media/{dir}/{name}"),
        }
    }

    fn directory(&self, dir: &str, create: bool) -> Result<OwnedFd, Errno> {
        let home = fs::openat(CWD, &self.home, DIRECTORY, Mode::empty())?;
        let media = child(&home, "media", create)?;
        child(&media, dir, create)
    }

    fn open(&self, dir: &str, name: &str) -> io::Result<File> {
        let root = self.directory(dir, false)?;
        regular(File::from(fs::openat(&root, name, READ, Mode::empty())?))
    }
}

/// Run by the core ticker even while the trace queue and voice are idle.
pub(crate) async fn sweep_on_tick(files: Option<MediaFiles>, now: impl Fn() -> Timestamp) {
    let Some(files) = files else {
        std::future::pending::<()>().await;
        return;
    };
    let mut interval = interval_at(Instant::now() + SWEEP_PERIOD, SWEEP_PERIOD);
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        let (files, now) = (files.clone(), now());
        let _ = tokio::task::spawn_blocking(move || files.sweep(now)).await;
    }
}

impl echo_screen_server::media::MediaReader for MediaFiles {
    fn read(&self, url_path: &str) -> Option<Vec<u8>> {
        let (dir, name) = parts(url_path)?;
        self.resolve(url_path)?;
        let file = self.open(dir, name).ok()?;
        let mut bytes = Vec::new();
        file.take(CAPACITY + 1).read_to_end(&mut bytes).ok()?;
        (u64::try_from(bytes.len()).ok()? <= CAPACITY).then_some(bytes)
    }
}

fn permitted(dir: &str, name: &str) -> bool {
    parts(&format!("/media/{dir}/{name}")).is_some()
}

fn parts(url: &str) -> Option<(&str, &str)> {
    if !echo_screen_contract::a2ui::validate::local_media(url) {
        return None;
    }
    let (dir, name) = url.strip_prefix("/media/")?.split_once('/')?;
    let extension = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
    matches!(extension.as_str(), "jpg" | "jpeg" | "png").then_some((dir, name))
}

fn child(parent: &OwnedFd, name: &str, create: bool) -> Result<OwnedFd, Errno> {
    if create {
        match fs::mkdirat(parent, name, Mode::RWXU) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(error) => return Err(error),
        }
    }
    fs::openat(parent, name, DIRECTORY, Mode::empty())
}

fn regular(file: File) -> io::Result<File> {
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(io::ErrorKind::InvalidData.into())
    }
}

struct Staged<'a> {
    dir: &'a OwnedFd,
    name: String,
    file: File,
}

impl<'a> Staged<'a> {
    fn new(dir: &'a OwnedFd) -> io::Result<Self> {
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let (name, file) = loop {
            let name = format!(
                ".media-{}-{}",
                std::process::id(),
                STAGING.fetch_add(1, Ordering::Relaxed)
            );
            match fs::openat(dir, name.as_str(), flags, PRIVATE_FILE) {
                Ok(file) => break (name, File::from(file)),
                Err(Errno::EXIST) => {}
                Err(error) => return Err(error.into()),
            }
        };
        let staged = Self { dir, name, file };
        fs::fchmod(&staged.file, PRIVATE_FILE)?;
        Ok(staged)
    }

    fn commit(&self, name: &str) -> Result<(), Errno> {
        fs::linkat(self.dir, self.name.as_str(), self.dir, name, AtFlags::empty())?;
        if let Err(error) = fs::fsync(self.dir) {
            let _ = fs::unlinkat(self.dir, name, AtFlags::empty());
            return Err(error);
        }
        Ok(())
    }
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        let _ = fs::unlinkat(self.dir, self.name.as_str(), AtFlags::empty());
    }
}

struct Stored<'a> {
    dir: &'a str,
    root: &'a OwnedFd,
    name: String,
    modified: Timestamp,
    bytes: u64,
}

fn inventory<'a>(dir: &'a str, root: &'a OwnedFd) -> impl Iterator<Item = Stored<'a>> {
    fs::Dir::read_from(root).into_iter().flatten().filter_map(move |entry| {
        let entry = entry.ok()?;
        let name = entry.file_name().to_str().ok()?;
        if !permitted(dir, name) {
            return None;
        }
        let fd = fs::openat(root, name, READ, Mode::empty()).ok()?;
        let metadata = regular(File::from(fd)).ok()?.metadata().ok()?;
        Some(Stored {
            dir,
            root,
            name: name.into(),
            modified: metadata.modified().ok()?,
            bytes: metadata.len(),
        })
    })
}

#[cfg(test)]
#[path = "media_tests.rs"]
mod tests;
