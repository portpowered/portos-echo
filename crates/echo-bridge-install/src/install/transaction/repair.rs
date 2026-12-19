//! Replace an A2 release that never ran, in place, with a staged release.
//!
//! A hook in `REPAIRABLE_HOOK_SHA256` proves its release never became stable:
//! init could not exec its `bin/boot`, and its device role could not pass
//! attestation, so no core ever started and no previous slot exists. Repair
//! leaves the release, hook and receipt exactly as a fresh install of the
//! staged release would, and keeps everything else, including the fork data
//! that rollback compares against.
use std::{
    fs::{File, TryLockError},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

use echo_boot::{Slot, layout};
use echo_contracts::a2::REPAIRABLE_HOOK_SHA256;
use rustix::fs::{Mode, OFlags};

use super::{
    Files, HOOK, Operation, Paths, ROOT, Receipt, Result, System, Volume,
    effects::mount,
    files, lifecycle, payload,
    payload::{ASSETS, Release},
    policy,
    receipt::{self, read_owned, save},
};

/// Directory under `bin/.install` holding a staged repair.
pub(super) const WORK: &str = "repair";
const READY: &str = "ready";
const VERSION: &str = "version";
const DIGEST: &str = "current.sha256";
/// Rules every repairable release added to the policy; repair keeps the policy.
const REPAIRABLE_RULES_SHA256: &str = "4331b2b823ca1721c9850aee6de9a4abd4a625e089fd48f07f9318fb49521b9c";

pub(in crate::install) fn run(files: &Files<'_>, ops: &mut impl System, stage: &Path) -> Result<&'static str> {
    let lock = files.protected(&files.path("/data/local"))?;
    lock.try_lock().map_err(|_| "installer already running")?;
    let p = Paths::new(files);
    let _supervisor = supervisor_down(files)?.ok_or("A2 supervisor is running")?;
    let work = p.work.join(WORK);
    let receipt = if files::exists(&work.join(READY))? {
        staged_receipt(files, &p)?
    } else {
        files::remove(&work)?;
        let receipt = repairable(files, &p)?;
        prepare(files, &p, &work, &receipt, stage)?;
        receipt
    };
    commit(files, ops, &p, &work, receipt)?;
    Ok("repaired")
}

/// Holds the boot lock when no supervisor holds it. Its roles die with it
/// (`boot::launcher::guard_parent`). `Ok(None)` means one does.
pub(in crate::install) fn supervisor_down(files: &Files<'_>) -> Result<Option<File>> {
    let path = files
        .path(layout::ROOT)
        .join(layout::BIN)
        .join(layout::BOOT_STATE)
        .join("supervisor.lock");
    let lock = File::from(
        rustix::fs::open(
            &path,
            OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(|_| "open boot lock")?,
    );
    let meta = lock.metadata().map_err(|_| "inspect boot lock")?;
    if !meta.is_file() || meta.uid() != files.root_uid || meta.mode() & 0o7077 != 0 || meta.nlink() != 1 {
        return Err("unsafe boot lock");
    }
    match lock.try_lock() {
        Ok(()) => Ok(Some(lock)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(_)) => Err("acquire boot lock"),
    }
}

pub(super) fn repairable_hook(hook: &str) -> bool {
    use sha2::{Digest as _, Sha256};
    files::hex_digest(&Sha256::digest(hook)).is_ok_and(|digest| REPAIRABLE_HOOK_SHA256.contains(&digest.as_str()))
}

fn repairable(files: &Files<'_>, p: &Paths) -> Result<Receipt> {
    let receipt = read_owned(files, p, repairable_hook)?;
    if !first_release(files, &receipt)? {
        return Err("only a release that never ran can be repaired");
    }
    if policy::rules_digest()? != REPAIRABLE_RULES_SHA256 {
        return Err("release changes the installed policy");
    }
    Ok(receipt)
}

/// The release a fresh install selected is still the only one: no update
/// or rollback ran, and boot never fell back to a previous slot.
pub(in crate::install) fn first_release(files: &Files<'_>, receipt: &Receipt) -> Result<bool> {
    if receipt.operation != Operation::Install || receipt.previous_release.is_some() {
        return Ok(false);
    }
    let current = receipt::slot(files, &Paths::new(files), layout::CURRENT)?;
    Ok(!lifecycle::selection(files, &current)?.is_some_and(|(slot, _)| slot == Slot::Previous))
}

fn prepare(files: &Files<'_>, p: &Paths, work: &Path, receipt: &Receipt, stage: &Path) -> Result<()> {
    let candidate = stage.join("bin/echo-bridge");
    let release = Release::verify(files, stage, &candidate)?;
    let digest = files::digest(files.trusted_file(&candidate)?)?;
    if receipt.current_release.as_deref() == Some(release.version.as_str())
        || digest == receipt::slot(files, p, layout::CURRENT)?
    {
        return Err("repair requires a different release");
    }
    if release.native == files::exists(&p.bin.join(layout::SCREEN_APK))? {
        return Err("release format differs from the installed runtime");
    }
    files.directory(work, ROOT, 0o700)?;
    let next = work.join(layout::NEXT);
    files.copy(files.trusted_file(&candidate)?, &next, ROOT, 0o755)?;
    if files::digest(files.trusted_file(&next)?)? != digest {
        return Err("candidate changed while staging");
    }
    release.prepare_slots(files, work, &next)?;
    // Only `next` moves into place; `bin/boot` is relinked to it there.
    files::remove(&work.join(layout::BOOT))?;
    files.write(&work.join(DIGEST), digest.as_bytes(), ROOT, 0o600)?;
    files.write(&work.join(VERSION), release.version.as_bytes(), ROOT, 0o600)?;
    files.write(&work.join(READY), b"", ROOT, 0o600)
}

/// A repair stopped after staging resumes from its own verified record.
fn staged_receipt(files: &Files<'_>, p: &Paths) -> Result<Receipt> {
    let receipt = receipt::read(files, p)?;
    if receipt.phase != super::Phase::Active
        || receipt.in_flight.is_some()
        || receipt.completed != super::STEPS
        || receipt.operation != Operation::Install
        || receipt.previous_release.is_some()
    {
        return Err("install recovery pending; retain installer recovery record");
    }
    Ok(receipt)
}

fn commit(files: &Files<'_>, ops: &mut impl System, p: &Paths, work: &Path, mut receipt: Receipt) -> Result<()> {
    let version = files::read_text(files.trusted_file(&work.join(VERSION))?, 64)?;
    if !payload::valid_version(&version) {
        return Err("invalid staged repair");
    }
    let hook = files::read_text(files.trusted_file(&p.hook)?, 4096)?;
    if hook != HOOK {
        rewrite_hook(files, ops, p)?;
    }
    let moves: Vec<(PathBuf, PathBuf)> = ASSETS
        .iter()
        .map(|(_, name, _)| (work.join(name), p.bin.join(name)))
        .chain([
            (work.join(DIGEST), p.work.join(DIGEST)),
            (work.join(layout::NEXT), p.bin.join(layout::CURRENT)),
        ])
        .collect();
    for (staged, target) in moves {
        if files::exists(&staged)? {
            files::rename(&staged, &target)?;
        }
    }
    files::link_boot(&p.bin, layout::CURRENT)?;
    // A fresh install starts without a boot journal.
    files::remove(&p.bin.join(layout::BOOT_STATE).join(layout::SELECTION))?;
    receipt.current_release = Some(version);
    save(files, p, &receipt)?;
    receipt::slot(files, p, layout::CURRENT)?;
    files::remove(work)
}

fn rewrite_hook(files: &Files<'_>, ops: &mut impl System, p: &Paths) -> Result<()> {
    let readonly = ops.readonly(Volume::System)?;
    mount(ops, Volume::System, false)?;
    let staged = p.hook.with_extension("new");
    let written = files::remove(&staged)
        .and_then(|()| files.write(&staged, HOOK.as_bytes(), ROOT, 0o644))
        .and_then(|()| ops.label(&staged, None))
        .and_then(|()| files::rename(&staged, &p.hook));
    let restored = mount(ops, Volume::System, readonly);
    written.and(restored)
}
