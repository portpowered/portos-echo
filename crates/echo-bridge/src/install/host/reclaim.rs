//! Check the complete removal set before unlinking anything. Resolve children
//! relative to open directories and refuse links, special files and foreign devices.
use std::{ffi::OsString, fs::File, os::unix::ffi::OsStrExt as _, path::Path};

use super::super::{files, payload::private_carry};
use echo_boot::Result;
use rustix::fs::{self as unix, AtFlags, Dev, FileType};

const UNSAFE: &str = "unsafe cache entry";
const CLASSES: [&str; 5] = [
    "codex-home/.tmp",
    "codex-home/cache",
    "codex-home/logs_*.sqlite",
    "bridge.log rotations",
    "bridge.trace rotations",
];

pub(super) fn remove(root: &File, device: Dev, emit: impl FnOnce(&str) -> Result<()>) -> Result<()> {
    if unix::fstat(root).map_err(|_| UNSAFE)?.st_dev != device {
        return Err(UNSAFE);
    }
    let codex_path = Path::new("codex-home");
    let codex = match unix::statat(root, codex_path, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(meta) if meta.st_dev == device => Some(files::source_dir(root, codex_path)?),
        Err(rustix::io::Errno::NOENT) => None,
        _ => return Err(UNSAFE),
    };
    let mut plan = candidates(root, Path::new(""))?;
    if let Some(codex) = &codex {
        plan.extend(candidates(codex, codex_path)?);
    }
    plan.sort_by_key(|entry| entry.class);
    for entry in &plan {
        entry.visit(device, None)?;
    }
    let mut totals = [0; CLASSES.len()];
    let result = plan
        .iter()
        .try_for_each(|entry| entry.visit(device, Some(&mut totals[entry.class])));
    let lines: Vec<_> = CLASSES
        .into_iter()
        .zip(totals)
        .map(|(class, bytes)| format!("{class}={bytes}"))
        .collect();
    emit(&lines.join("\n"))?;
    result
}

struct Candidate<'a> {
    parent: &'a File,
    name: OsString,
    kind: FileType,
    class: usize,
}

impl Candidate<'_> {
    fn visit(&self, device: Dev, removed: Option<&mut u64>) -> Result<()> {
        visit(self.parent, Path::new(&self.name), device, Some(self.kind), 0, removed)
    }
}

fn candidates<'a>(parent: &'a File, relative: &Path) -> Result<Vec<Candidate<'a>>> {
    let mut result = Vec::new();
    for name in names(parent)? {
        let name = name?;
        if let Some((kind, class)) = private_carry::class(&relative.join(&name)) {
            result.push(Candidate {
                parent,
                name,
                kind,
                class,
            });
        }
    }
    Ok(result)
}

fn names(parent: &File) -> Result<impl Iterator<Item = Result<OsString>>> {
    let entries = unix::Dir::read_from(parent).map_err(|_| UNSAFE)?;
    Ok(entries.filter_map(|entry| match entry {
        Ok(entry) if matches!(entry.file_name().to_bytes(), b"." | b"..") => None,
        Ok(entry) => Some(Ok(std::ffi::OsStr::from_bytes(entry.file_name().to_bytes()).to_owned())),
        Err(_) => Some(Err(UNSAFE)),
    }))
}

fn visit(
    parent: &File,
    name: &Path,
    device: Dev,
    expected: Option<FileType>,
    depth: u8,
    mut removed: Option<&mut u64>,
) -> Result<()> {
    let meta = unix::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| UNSAFE)?;
    let kind = FileType::from_raw_mode(meta.st_mode);
    if depth == 64 || meta.st_dev != device || expected.is_some_and(|expected| expected != kind) {
        return Err(UNSAFE);
    }
    match kind {
        FileType::Directory => {
            let dir = files::source_dir(parent, name)?;
            for child in names(&dir)? {
                visit(
                    &dir,
                    Path::new(&child?),
                    device,
                    None,
                    depth + 1,
                    removed.as_deref_mut(),
                )?;
            }
            if removed.is_some() {
                unix::unlinkat(parent, name, AtFlags::REMOVEDIR).map_err(|_| "remove cache directory")?;
            }
        }
        FileType::RegularFile if meta.st_nlink == 1 => {
            if let Some(total) = removed {
                let size = u64::try_from(meta.st_size).map_err(|_| UNSAFE)?;
                let next = total.checked_add(size).ok_or(UNSAFE)?;
                unix::unlinkat(parent, name, AtFlags::empty()).map_err(|_| "remove cache file")?;
                *total = next;
            }
        }
        _ => return Err(UNSAFE),
    }
    Ok(())
}
