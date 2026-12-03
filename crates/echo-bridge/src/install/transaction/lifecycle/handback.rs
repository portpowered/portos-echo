use std::{
    ffi::OsStr,
    fs::File,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};

use rustix::fs::FileType;
use sha2::{Digest, Sha256};

use super::super::super::files::CORE;
use super::{Files, ROOT, Result, files, layout, payload};

const LEGACY_ROOT: &str = "/data/local/echo-bridge";
const DATA: [&str; 2] = [layout::PRIVATE, layout::HOME];
const CODEX_HOME: &str = "codex-home";
const TMP: &str = "tmp";

#[derive(Clone, Copy)]
enum DigestScope {
    Private { prune_tmp: bool },
    CodexHome,
    Full,
}

pub(in crate::install::transaction) fn record_fork_data(files: &Files<'_>, work: &Path) -> Result<()> {
    let preimage = signatures(files, true)?;
    files.write(&work.join("fork-data"), preimage.as_bytes(), ROOT, 0o600)
}

fn signatures(files: &Files<'_>, prune_tmp: bool) -> Result<String> {
    let mut combined = String::new();
    for name in DATA {
        let scope = if name == layout::PRIVATE {
            DigestScope::Private { prune_tmp }
        } else {
            DigestScope::Full
        };
        match payload::legacy_dir(files, name)? {
            Some(source) => combined.push_str(&files::hex_digest(&digest_tree(&source, 32, scope)?)?),
            None => combined.push('-'),
        }
        combined.push('\n');
    }
    Ok(combined)
}

fn digest_tree(dir: &File, depth: u8, scope: DigestScope) -> Result<sha2::digest::Output<Sha256>> {
    if depth == 0 {
        return Err("legacy state too deep");
    }
    let mut hash = Sha256::new();
    for (name, directory) in entries(dir)? {
        if matches!(scope, DigestScope::Private { .. }) && transient(&name) {
            continue;
        }
        let path = Path::new(OsStr::from_bytes(&name));
        if matches!(scope, DigestScope::CodexHome) && directory && path == Path::new(TMP) {
            files::source_dir(dir, path)?;
            continue;
        }
        hash.update((name.len() as u64).to_be_bytes());
        hash.update(&name);
        hash.update([u8::from(directory)]);
        if directory {
            let child_scope =
                if matches!(scope, DigestScope::Private { prune_tmp: true }) && path == Path::new(CODEX_HOME) {
                    DigestScope::CodexHome
                } else {
                    DigestScope::Full
                };
            hash.update(digest_tree(&files::source_dir(dir, path)?, depth - 1, child_scope)?);
        } else {
            let file = files::read_at(dir, path)?;
            let metadata = file.metadata().map_err(|_| "inspect legacy state")?;
            hash.update(metadata.mode().to_be_bytes());
            hash.update(files::digest(file)?.as_bytes());
        }
    }
    Ok(hash.finalize())
}

fn entries(dir: &File) -> Result<Vec<(Vec<u8>, bool)>> {
    use rustix::fs::Dir;
    let mut files = Vec::new();
    for entry in Dir::read_from(dir).map_err(|_| "read handback data")? {
        let entry = entry.map_err(|_| "read handback path")?;
        let name = entry.file_name().to_bytes();
        if !matches!(name, b"." | b"..") {
            files.push((name.to_vec(), entry.file_type() == FileType::Directory));
        }
    }
    files.sort_unstable();
    Ok(files)
}

fn transient(name: &[u8]) -> bool {
    matches!(
        name,
        b"run" | b"bridge.pid" | b"bridge.trace" | b"bridge.log" | b"stop" | b"finished"
    )
}

fn keep_legacy(name: &[u8]) -> bool {
    matches!(name, b"bridge.toml" | b"launch.sh")
}

pub(super) fn prepare(files: &Files<'_>, work: &Path, target: &Path) -> Result<()> {
    let expected = files::read_text(files.trusted_file(&work.join("fork-data"))?, 130)?;
    // Older installers included tmp in this same two-line preimage. Verify
    // against their full digest and use the matching mode for both checks.
    let prune_tmp = expected == signatures(files, true)?;
    if !prune_tmp && expected != signatures(files, false)? {
        return Err("legacy private or home data diverged; fork rollback refused");
    }
    let legacy_root = files.path(LEGACY_ROOT);
    if !files::exists(&legacy_root)? {
        return files.write(&target.join("no-legacy-data"), b"", ROOT, 0o600);
    }
    files.protected(&legacy_root)?;
    for name in DATA {
        let source = payload::check_private_dir(files, &files.path(layout::ROOT).join(name))?;
        let destination = target.join(name);
        if name == layout::PRIVATE {
            copy_private(files, &source, &destination, target)?;
        } else {
            files::copy_tree(files, &source, &destination, CORE, 0o700, 32)?;
        }
    }
    if expected != signatures(files, prune_tmp)? {
        return Err("legacy private or home data changed during handback");
    }
    Ok(())
}

fn copy_private(files: &Files<'_>, source: &File, destination: &Path, work: &Path) -> Result<()> {
    files.directory(destination, CORE, 0o700)?;
    if let Some(legacy) = payload::legacy_dir(files, layout::PRIVATE)? {
        copy_entries(files, &legacy, destination, keep_legacy)?;
    }
    copy_entries(files, source, destination, |name| {
        !keep_legacy(name) && !transient(name)
    })?;
    payload::migrate_saved_configs(files, destination, work, false)
}

fn copy_entries(files: &Files<'_>, source: &File, target: &Path, include: impl Fn(&[u8]) -> bool) -> Result<()> {
    for (name, directory) in entries(source)? {
        if !include(&name) {
            continue;
        }
        let path = Path::new(OsStr::from_bytes(&name));
        if directory {
            files::copy_tree_filtered(
                files,
                &files::source_dir(source, path)?,
                &target.join(path),
                CORE,
                0o700,
                32,
                |child, kind| path == Path::new(CODEX_HOME) && child == Path::new(TMP) && kind == FileType::Directory,
            )?;
        } else {
            let input = files::read_at(source, path)?;
            let mode = files::mode(&input.metadata().map_err(|_| "inspect handback data")?);
            files.copy(input, &target.join(path), CORE, mode & 0o700)?;
        }
    }
    Ok(())
}

pub(super) fn publish(files: &Files<'_>, work: &Path) -> Result<()> {
    if files::exists(&work.join("no-legacy-data"))? {
        return Ok(());
    }
    for name in DATA {
        let target = legacy(files, name);
        if files::exists(&target)? {
            files::rename(&target, &work.join(format!("legacy-{name}")))?;
        }
        files::rename(&work.join(name), &target)?;
    }
    Ok(())
}

pub(super) fn restore(files: &Files<'_>, work: &Path) -> Result<()> {
    if files::exists(&work.join("no-legacy-data"))? {
        return Ok(());
    }
    for name in DATA.into_iter().rev() {
        let target = legacy(files, name);
        let backup = work.join(format!("legacy-{name}"));
        if files::exists(&backup)? {
            files::remove(&target)?;
            files::rename(&backup, &target)?;
        } else if !files::exists(&work.join(name))? {
            files::remove(&target)?;
        }
    }
    Ok(())
}

fn legacy(files: &Files<'_>, name: &str) -> PathBuf {
    files.path(LEGACY_ROOT).join(name)
}
