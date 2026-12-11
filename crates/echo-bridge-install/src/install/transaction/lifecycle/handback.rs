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
use payload::private_carry::{self, API_HOME, API_TMP_CAPABILITY, ApiHome, LabResidue, PRIMARY_HOME};

const LEGACY_ROOT: &str = "/data/local/echo-bridge";
const DATA: [&str; 2] = [layout::PRIVATE, layout::HOME];

#[derive(Clone, Copy)]
enum PrivateScope {
    Full,
    PrimaryTmp,
    ManagedTmp,
}

#[derive(Clone, Copy)]
enum DigestScope<'a> {
    Private {
        scope: PrivateScope,
        residue: &'a LabResidue,
    },
    CodexHome,
    Full,
}

pub(in crate::install::transaction) fn record_fork_data(files: &Files<'_>, work: &Path) -> Result<()> {
    let scope = if fork_has_managed_api_home(files)? {
        PrivateScope::ManagedTmp
    } else {
        PrivateScope::PrimaryTmp
    };
    let preimage = signatures(files, scope)?;
    files.write(&work.join("fork-data"), preimage.as_bytes(), ROOT, 0o600)
}

fn fork_has_managed_api_home(files: &Files<'_>) -> Result<bool> {
    match payload::legacy_dir(files, layout::PRIVATE)? {
        Some(private) => Ok(private_carry::api_home(&private)? == ApiHome::Managed),
        None => Ok(false),
    }
}

fn signatures(files: &Files<'_>, private_scope: PrivateScope) -> Result<String> {
    let mut combined = String::new();
    for name in DATA {
        match payload::legacy_dir(files, name)? {
            Some(source) => {
                let digest = if name == layout::PRIVATE {
                    let residue = LabResidue::inspect(files, &source)?;
                    if residue.present() && matches!(private_scope, PrivateScope::Full) {
                        return Err("legacy private or home data diverged; fork rollback refused");
                    }
                    let digest = digest_tree(
                        &source,
                        32,
                        DigestScope::Private {
                            scope: private_scope,
                            residue: &residue,
                        },
                    )?;
                    residue.unchanged(files, &source)?;
                    digest
                } else {
                    digest_tree(&source, 32, DigestScope::Full)?
                };
                combined.push_str(&files::hex_digest(&digest)?);
            }
            None => combined.push('-'),
        }
        combined.push('\n');
    }
    Ok(combined)
}

fn digest_tree(dir: &File, depth: u8, scope: DigestScope<'_>) -> Result<sha2::digest::Output<Sha256>> {
    if depth == 0 {
        return Err("legacy state too deep");
    }
    let mut hash = Sha256::new();
    let private_scope = match scope {
        DigestScope::Private { scope, .. } => Some(scope),
        _ => None,
    };
    if matches!(private_scope, Some(PrivateScope::ManagedTmp)) {
        hash.update(API_TMP_CAPABILITY);
        hash.update([0]);
    }
    for (name, directory) in entries(dir)? {
        if private_scope.is_some() && transient(&name) {
            continue;
        }
        let path = Path::new(OsStr::from_bytes(&name));
        if let DigestScope::Private { residue, .. } = scope
            && residue.skip(path)
        {
            continue;
        }
        if matches!(scope, DigestScope::CodexHome) && directory && private_carry::startup_tmp(path, FileType::Directory)
        {
            files::source_dir(dir, path)?;
            continue;
        }
        hash.update((name.len() as u64).to_be_bytes());
        hash.update(&name);
        hash.update([u8::from(directory)]);
        if directory {
            let child = files::source_dir(dir, path)?;
            let child_scope = match private_scope {
                Some(PrivateScope::PrimaryTmp | PrivateScope::ManagedTmp) if path == Path::new(PRIMARY_HOME) => {
                    DigestScope::CodexHome
                }
                Some(PrivateScope::ManagedTmp)
                    if path == Path::new(API_HOME) && private_carry::managed_api_home(&child)? =>
                {
                    DigestScope::CodexHome
                }
                _ => DigestScope::Full,
            };
            hash.update(digest_tree(&child, depth - 1, child_scope)?);
        } else {
            let file = match scope {
                DigestScope::Private { residue, .. } => residue.read(dir, path)?,
                _ => files::read_at(dir, path)?,
            };
            let metadata = file.metadata().map_err(|_| "inspect legacy state")?;
            hash.update(metadata.mode().to_be_bytes());
            hash.update(files::digest(file)?.as_bytes());
        }
    }
    if let DigestScope::Private { residue, .. } = scope {
        hash = residue.bind(hash);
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
    let scope = recorded_scope(files, &expected)?;
    let legacy_root = files.path(LEGACY_ROOT);
    if !files::exists(&legacy_root)? {
        return files.write(&target.join("no-legacy-data"), b"", ROOT, 0o600);
    }
    files.protected(&legacy_root)?;
    for name in DATA {
        let path = files.path(layout::ROOT).join(name);
        let destination = target.join(name);
        if name == layout::PRIVATE {
            let source = payload::check_private_dir(files, &path)?;
            copy_private(files, &source, &destination, target)?;
        } else {
            // The exec role's workspace is tool output the fork never had: any
            // depth, links and other owners. It stays behind (ADR 0049).
            let source = payload::check_home_dir(files, &path)?;
            files::copy_tree_filtered(files, &source, &destination, CORE, 0o700, 32, |name, _| {
                name == Path::new("workspace")
            })?;
        }
    }
    if expected != signatures(files, scope)? {
        return Err("legacy private or home data changed during handback");
    }
    Ok(())
}

fn recorded_scope(files: &Files<'_>, expected: &str) -> Result<PrivateScope> {
    use PrivateScope::{Full, ManagedTmp, PrimaryTmp};
    let (current, historical): (_, &[_]) = if fork_has_managed_api_home(files)? {
        (ManagedTmp, &[PrimaryTmp, Full])
    } else {
        (PrimaryTmp, &[Full])
    };
    if expected == signatures(files, current)? {
        return Ok(current);
    }
    // Wider historical scopes may include scratch links. Only a computed,
    // exactly matching preimage can authorize handback.
    for &scope in historical {
        if signatures(files, scope).is_ok_and(|preimage| preimage == expected) {
            return Ok(scope);
        }
    }
    Err("legacy private or home data diverged; fork rollback refused")
}

fn copy_private(files: &Files<'_>, source: &File, destination: &Path, work: &Path) -> Result<()> {
    files.directory(destination, CORE, 0o700)?;
    let allow_api_tmp = if let Some(legacy) = payload::legacy_dir(files, layout::PRIVATE)? {
        let residue = LabResidue::inspect(files, &legacy)?;
        copy_entries(files, &legacy, destination, false, &residue, keep_legacy)?;
        residue.unchanged(files, &legacy)?;
        // Forward copy normalizes modes. Preserve scratch that did not qualify
        // for pruning before that normalization.
        private_carry::api_home(&legacy)? != ApiHome::Retained
    } else {
        true
    };
    copy_entries(
        files,
        source,
        destination,
        allow_api_tmp,
        &LabResidue::default(),
        |name| !keep_legacy(name) && !transient(name),
    )?;
    payload::migrate_saved_configs(files, destination, work, false)
}

fn copy_entries(
    files: &Files<'_>,
    source: &File,
    target: &Path,
    allow_api_tmp: bool,
    residue: &LabResidue,
    include: impl Fn(&[u8]) -> bool,
) -> Result<()> {
    for (name, directory) in entries(source)? {
        if !include(&name) {
            continue;
        }
        let path = Path::new(OsStr::from_bytes(&name));
        if directory {
            let directory = files::source_dir(source, path)?;
            let prune_tmp = path == Path::new(PRIMARY_HOME)
                || (allow_api_tmp && path == Path::new(API_HOME) && private_carry::managed_api_home(&directory)?);
            files::copy_tree_filtered(files, &directory, &target.join(path), CORE, 0o700, 32, |child, kind| {
                prune_tmp && private_carry::startup_tmp(child, kind)
            })?;
        } else {
            let input = residue.read(source, path)?;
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
