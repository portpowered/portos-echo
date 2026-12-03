use std::{fs::File, os::unix::fs::MetadataExt, path::Path, time::Duration};

use echo_boot::{Result, layout};
use echo_core_api::{Clock, SystemClock};
use rustix::fs::{self as unix, AtFlags, Mode, OFlags};

use super::super::files::{self, CORE, Files};

pub(super) fn private(files: &Files<'_>) -> Result<File> {
    let root = files.protected(&files.path(layout::ROOT))?;
    let dir = files::source_dir(&root, Path::new(layout::PRIVATE))?;
    check_dir(&dir)?;
    Ok(dir)
}

fn run_dir(files: &Files<'_>) -> Result<File> {
    let dir = files::source_dir(&private(files)?, Path::new(layout::RUN))?;
    check_dir(&dir)?;
    Ok(dir)
}

fn check_dir(dir: &File) -> Result<()> {
    let meta = dir.metadata().map_err(|_| "inspect setup directory")?;
    if (meta.uid(), meta.gid(), files::mode(&meta)) != (CORE.0, CORE.1, 0o700) {
        return Err("unsafe setup directory");
    }
    Ok(())
}

pub(super) fn read(files: &Files<'_>, leaf: &str) -> Result<File> {
    let file = files::read_at(private(files)?, Path::new(leaf))?;
    check_file(&file)?;
    Ok(file)
}

fn check_file(file: &File) -> Result<()> {
    let meta = file.metadata().map_err(|_| "inspect setup file")?;
    if meta.uid() != CORE.0 || files::mode(&meta) != 0o600 {
        return Err("unsafe setup file");
    }
    Ok(())
}

pub(super) fn request_park(files: &Files<'_>) -> Result<()> {
    let run = run_dir(files)?;
    match unix::openat(
        &run,
        layout::STOP,
        OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::NOFOLLOW,
        Mode::RUSR | Mode::WUSR,
    ) {
        Ok(fd) => (files.set_owner)(&File::from(fd), CORE)?,
        Err(rustix::io::Errno::EXIST) => check_file(&files::read_at(&run, Path::new(layout::STOP))?)?,
        Err(_) => return Err("request supervisor park"),
    }
    Ok(())
}

pub(super) fn park(files: &Files<'_>) -> Result<()> {
    wait_for_park(files, None)
}

/// Parks for a supervisor that is not running; the caller holds its lock.
/// Writes the acknowledgement it would have written, after the same check.
pub(super) fn park_down(files: &Files<'_>) -> Result<()> {
    if super::observations::children_running(files)? {
        return Err("A2 children are still active");
    }
    request_park(files)?;
    let run = run_dir(files)?;
    match unix::unlinkat(&run, layout::FINISHED, AtFlags::empty()) {
        Ok(()) | Err(rustix::io::Errno::NOENT) => (),
        Err(_) => return Err("replace park acknowledgement"),
    }
    let fd = unix::openat(
        &run,
        layout::FINISHED,
        OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::NOFOLLOW,
        Mode::RUSR | Mode::WUSR,
    )
    .map_err(|_| "acknowledge park")?;
    (files.set_owner)(&File::from(fd), CORE)?;
    parked(files)
}

pub(super) fn park_fresh(files: &Files<'_>) -> Result<()> {
    let run = run_dir(files)?;
    let previous = match unix::statat(&run, layout::FINISHED, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => Some(files::read_at(&run, Path::new(layout::FINISHED))?),
        Err(rustix::io::Errno::NOENT) => None,
        Err(_) => return Err("inspect previous park acknowledgement"),
    };
    // Keep the old file open until the new acknowledgement is verified so
    // inode reuse cannot make an earlier park look like the current one.
    wait_for_park(files, previous.as_ref())
}

fn wait_for_park(files: &Files<'_>, previous: Option<&File>) -> Result<()> {
    let old = previous.map(marker_identity).transpose()?;
    request_park(files)?;
    let deadline = SystemClock.now().monotonic + Duration::from_secs(8);
    loop {
        if parked_identity(files).is_ok_and(|current| Some(current) != old) {
            return Ok(());
        }
        if SystemClock.now().monotonic >= deadline {
            return Err("supervisor did not acknowledge park");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub(super) fn parked(files: &Files<'_>) -> Result<()> {
    parked_identity(files).map(drop)
}

fn parked_identity(files: &Files<'_>) -> Result<(u64, u64)> {
    let run = run_dir(files)?;
    let marker = |leaf| {
        let file = files::read_at(&run, Path::new(leaf))?;
        check_file(&file)?;
        if file.metadata().map_err(|_| "inspect park marker")?.len() != 0 {
            return Err("invalid park marker");
        }
        Ok(file)
    };
    marker(layout::STOP)?;
    let finished = marker(layout::FINISHED)?;
    if super::observations::children_running(files)? {
        return Err("A2 children are still active");
    }
    marker_identity(&finished)
}

fn marker_identity(file: &File) -> Result<(u64, u64)> {
    let meta = file.metadata().map_err(|_| "inspect park acknowledgement")?;
    Ok((meta.dev(), meta.ino()))
}

pub(super) fn resume(files: &Files<'_>) -> Result<()> {
    let run = run_dir(files)?;
    match unix::unlinkat(run, layout::STOP, AtFlags::empty()) {
        Ok(()) | Err(rustix::io::Errno::NOENT) => Ok(()),
        Err(_) => Err("release supervisor park"),
    }
}

pub(super) fn replace(files: &Files<'_>, leaf: &str, bytes: &[u8]) -> Result<()> {
    parked(files)?;
    let dir = private(files)?;
    let work = files.path("/data/local/echo/bin/.install");
    let root = files.protected(&work)?;
    let temp = ".account-write";
    let temporary = work.join(temp);
    files::remove(&temporary)?;
    let result = files.write(&temporary, bytes, CORE, 0o600).and_then(|()| {
        unix::renameat(&root, temp, &dir, leaf).map_err(|_| "replace private file")?;
        dir.sync_all().map_err(|_| "sync private file")
    });
    files::remove(&temporary).and(result)
}

pub(super) fn replace_key(files: &Files<'_>, leaf: &str, bytes: &[u8]) -> Result<()> {
    if leaf.is_empty()
        || leaf.len() > 64
        || leaf.starts_with('.')
        || !leaf
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        || matches!(
            leaf,
            "bridge.toml" | "bridge.log" | "bridge.trace" | "screen-pairing.txt" | "launch.sh"
        )
        || !bytes.iter().all(|byte| (b' '..=b'~').contains(byte))
        || bytes.first() == Some(&b' ')
        || bytes.last() == Some(&b' ')
    {
        return Err("invalid private credential");
    }
    let config = files::read_text(read(files, layout::CONFIG)?, 1024 * 1024)?;
    let config = echo_config::BridgeConfig::from_toml_str(&config).map_err(|_| "invalid setup config")?;
    if config.live.mode != echo_config::LiveMode::ApiKey
        || config.live.credential_file != Path::new(super::ROOT).join(layout::PRIVATE).join(leaf)
    {
        return Err("API key target differs from installed config");
    }
    replace(files, leaf, bytes)
}
