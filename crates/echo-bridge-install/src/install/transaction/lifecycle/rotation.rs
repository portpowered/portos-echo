use std::path::{Path, PathBuf};

use echo_boot::Slot;

use crate::{
    exec_role::launch::{self, INSTALLED, Owners},
    screen_apk,
};

use super::{
    Files, Lifecycle, Operation, Outcome, Paths, ROOT, Receipt, Result, Step, begin, files, layout, park,
    payload::Release, save, selection, slot,
};

/// Slot digests in the installer directory. They are a few bytes each, so
/// prepare backs them up by copy; release files are never copied.
const DIGESTS: [&str; 2] = ["current.sha256", "previous.sha256"];

pub(super) fn update(
    files: &Files<'_>,
    ops: &mut impl Lifecycle,
    p: &Paths,
    active: &Receipt,
    stage: &str,
    approved: Option<&str>,
) -> Result<Outcome> {
    let stage = files.path(stage);
    let candidate = stage.join("bin/echo-bridge");
    let release = Release::verify(files, &stage, &candidate)?;
    let digest = files::digest(files.trusted_file(&candidate)?)?;
    let current = slot(files, p, layout::CURRENT)?;
    let selected = selection(files, &current)?;
    if let Some(version) = approved {
        if version != release.version || !release.native {
            return Err("incompatible");
        }
        if selected != Some((Slot::Current, true)) {
            return Err("busy");
        }
    }
    check_assets(files, p, &stage, &release)?;
    if active.current_release.as_deref() == Some(&release.version) {
        return if digest == current && selected == Some((Slot::Current, true)) {
            Ok(Outcome::Unchanged(release.version))
        } else {
            Err("requested version is not the stable installed release")
        };
    }
    let retain = retained(selected, active.previous_release.is_some())
        .map(|good| retention(files, p, active, good))
        .transpose()?;
    if digest == current || retain.as_ref().is_some_and(|(_, good, _)| *good == digest) {
        return Err("different release has an identical executable");
    }
    if release.native {
        let signer = slot_signer(files, &candidate)?;
        if let Some((good, _, _)) = &retain {
            require_signer(signer, slot_signer(files, &p.bin.join(good.name()))?)?;
        }
        check_installed_signer(files, ops, signer)?;
    }
    let native = release.native;
    let rotation = Rotation {
        candidate,
        digest,
        version: release.version,
        retain,
        operation: Operation::Update,
    };
    let outcome = rotate(files, ops, p, active, &rotation)?;
    if native {
        // Codex's tools are on by default (B2). The rotation has committed, so
        // a failure only leaves them off until the next update.
        let _ = super::payload::exec_table::enable(files, &p.root.join(layout::PRIVATE), &p.work);
        // An old release's own default pack is a dead download now (best effort, as above).
        let _ = super::payload::bundled_packs::prune(files, &p.root.join(layout::PRIVATE), &p.work);
        // The notes tools retired (B6): copy home/notes into the exec workspace
        // now, not at the previous release's next launch. Every launch retries
        // a failed copy, and home/notes stays in place.
        let _ = launch::adopt_notes(&p.root, exec_owners(files));
    }
    // Last, so the restarted supervisor reads the config written above.
    if approved.is_none() {
        let _ = super::restart_boot_services(ops);
    }
    super::warm_releases(ops, p);
    Ok(outcome)
}

/// The slot an update keeps as the fallback, if any. The current slot
/// qualifies only when stable (`lifecycle::selection`). Otherwise an existing
/// previous slot does, whether or not boot selected it: boot never attempts
/// it, and an update only ever retains a release it already trusted. Its
/// failed tries count the current release and stay until the previous one
/// reports ready again, which an older release may never do. With neither,
/// the update replaces the unproven current release and retains nothing.
///
/// Refusing instead blocked the update meant to fix a bad release: within a
/// minute of every core start on supervisors before 2026-12-23, and for good
/// on a first install whose release never stabilized (2026-12-23).
fn retained(selected: Option<(Slot, bool)>, previous: bool) -> Option<Slot> {
    match selected {
        Some((Slot::Current, true)) => Some(Slot::Current),
        _ => previous.then_some(Slot::Previous),
    }
}

/// The retained slot, its verified digest and its release version.
fn retention(files: &Files<'_>, p: &Paths, active: &Receipt, good: Slot) -> Result<(Slot, String, String)> {
    let version = match good {
        Slot::Current => active.current_release.clone(),
        Slot::Previous => active.previous_release.clone(),
    }
    .ok_or("missing stable release version")?;
    Ok((good, slot(files, p, good.name())?, version))
}

/// The installed owners on the device; a non-root test run owns everything.
fn exec_owners(files: &Files<'_>) -> Owners {
    if files.root_uid == 0 {
        return INSTALLED;
    }
    let me = (files.root_uid, rustix::process::getgid().as_raw());
    Owners { core: me, exec: me }
}

fn check_assets(files: &Files<'_>, p: &Paths, stage: &Path, release: &Release) -> Result<()> {
    if release.native == files::exists(&p.bin.join(layout::SCREEN_APK))? {
        return Err("release format differs from the installed runtime");
    }
    // Both slots consume the same runtime paths. Equality is the compatibility
    // proof while boot can switch executables without switching auxiliary files.
    for &(source, name, _) in release.assets() {
        if files::digest(files.trusted_file(&stage.join(source))?)?
            != files::digest(files.trusted_file(&p.bin.join(name))?)?
        {
            return Err("release changes shared A2 assets; a verified previous slot requires compatible assets");
        }
    }
    Ok(())
}

pub(super) fn rollback(files: &Files<'_>, ops: &mut impl Lifecycle, p: &Paths, active: &Receipt) -> Result<Outcome> {
    let version = active.previous_release.clone().ok_or("missing previous version")?;
    let candidate = p.bin.join(layout::PREVIOUS);
    if !files::exists(&p.bin.join(layout::SCREEN_APK))? {
        check_installed_signer(files, ops, slot_signer(files, &candidate)?)?;
    }
    let rotation = Rotation {
        candidate,
        digest: slot(files, p, layout::PREVIOUS)?,
        version,
        retain: None,
        operation: Operation::Rollback,
    };
    let outcome = rotate(files, ops, p, active, &rotation)?;
    let _ = super::restart_boot_services(ops);
    super::warm_releases(ops, p);
    Ok(outcome)
}

fn slot_signer(files: &Files<'_>, slot: &Path) -> Result<[u8; 32]> {
    let apk = screen_apk::selected(files.trusted_file(slot)?)?.ok_or("missing embedded screen APK")?;
    screen_apk::screen_signer(&apk)
}

fn check_installed_signer(files: &Files<'_>, ops: &impl Lifecycle, candidate: [u8; 32]) -> Result<()> {
    if let Some(installed) = ops.installed_screen_signer(files)? {
        require_signer(candidate, installed)?;
    }
    Ok(())
}

fn require_signer(candidate: [u8; 32], expected: [u8; 32]) -> Result<()> {
    (candidate == expected)
        .then_some(())
        .ok_or("incompatible screen APK signer")
}

struct Rotation {
    candidate: PathBuf,
    digest: String,
    version: String,
    retain: Option<(Slot, String, String)>,
    operation: Operation,
}

/// One reversible step of a commit. Both are single atomic directory
/// operations on `/data`; neither writes file contents.
#[derive(Clone, Copy)]
enum Move<'a> {
    Exchange(&'a Path, &'a Path),
    Rename(&'a Path, &'a Path),
}

impl Move<'_> {
    fn apply(self) -> Result<()> {
        fault()?;
        match self {
            Self::Exchange(first, second) => files::exchange(first, second),
            Self::Rename(from, to) => files::rename(from, to),
        }
    }

    fn undo(self) -> Result<()> {
        match self {
            Self::Exchange(first, second) => files::exchange(first, second),
            Self::Rename(from, to) => files::rename(to, from),
        }
    }
}

// Rotation peak on /data (computed, see docs/program/baselines.md):
//   new bytes = one staged bridge (already on /data before the update starts)
//             + two digest files and their backups (64 bytes each).
// The staged bridge is renamed into the installer directory, and the slots
// change by rename-exchange, so no release file is ever copied. The release
// that leaves both slots is freed only after the receipt commits (and, when it
// is `bin/boot`, after boot is re-linked to the retained release), and a
// retired shared asset only once no release left in `bin` needs it.
fn rotate(
    files: &Files<'_>,
    ops: &mut impl Lifecycle,
    p: &Paths,
    active: &Receipt,
    change: &Rotation,
) -> Result<Outcome> {
    let work = p.work.join("rotation");
    let next = work.join(layout::NEXT);
    let current = p.bin.join(layout::CURRENT);
    let previous = p.bin.join(layout::PREVIOUS);
    let mut slots = Slots {
        work: &work,
        plan: plan(change, &next, &current, &previous)?,
        done: Vec::new(),
    };
    park(files, ops)?;
    let moved = match prepare(files, p, &work, change) {
        Ok(moved) => moved,
        Err((error, moved)) => {
            return_candidate(&work, change, moved)?;
            files::remove(&work)?;
            ops.resume(files)?;
            return Err(error);
        }
    };
    if let Err(error) = commit(files, ops, p, active, change, &mut slots) {
        restore(files, p, active, &slots)
            .and_then(|()| return_candidate(&work, change, moved))
            .and_then(|()| files::remove(&work))
            .and_then(|()| ops.resume(files))
            .map_err(|_| "slot restoration incomplete; retain installer recovery record")?;
        return Err(error);
    }
    files::remove(&work)?;
    // The supervisor follows the release that already ran: the retained one
    // after an update, the restored one after a rollback. Its earlier file
    // goes with its last link. A failure here keeps the earlier supervisor,
    // which is still a whole release. An update that retains nothing keeps
    // the supervisor that is running now, the replaced release's, so the
    // candidate is never the supervisor that judges it.
    let boot = match (&change.retain, change.operation) {
        (Some(_), _) => Some(layout::PREVIOUS),
        (None, Operation::Rollback) => Some(layout::CURRENT),
        (None, _) => None,
    };
    if let Some(boot) = boot {
        let _ = files::link_boot(&p.bin, boot);
    }
    // Only a committed rotation frees a retired asset, and only when no
    // release left in `bin` needs it. A failure or crash here keeps the asset,
    // which the next rotation frees; the rotation itself already succeeded.
    let _ = super::retired::sweep(files, p);
    Ok(Outcome::Rotated(change.version.clone()))
}

/// The slot moves for a change. `bin/current` names a whole, link-checked
/// release before and after every move, so a supervisor started after a crash
/// at any point still finds one; `bin/previous` is the retained release or
/// briefly the release being replaced. The replaced release waits in `next`
/// inside the rotation directory for restore.
fn plan<'a>(change: &Rotation, next: &'a Path, current: &'a Path, previous: &'a Path) -> Result<Vec<Move<'a>>> {
    Ok(match (change.operation, &change.retain) {
        // current := candidate; previous := the old current.
        (Operation::Update, Some((Slot::Current, _, _))) => vec![
            Move::Exchange(next, current),
            if files::exists(previous)? {
                Move::Exchange(next, previous)
            } else {
                Move::Rename(next, previous)
            },
        ],
        // current := candidate; previous stays the retained release, or with
        // none retained the old current leaves both slots.
        (Operation::Update, Some((Slot::Previous, _, _)) | None) => vec![Move::Exchange(next, current)],
        // current := previous; the old current leaves both slots.
        (Operation::Rollback, None) => vec![Move::Exchange(previous, current), Move::Rename(previous, next)],
        _ => return Err("invalid slot rotation"),
    })
}

/// Stages the candidate and the digests. Slot names in `bin` are untouched, so
/// a crash here leaves both slots bootable. Returns whether the candidate was
/// moved out of its stage (restored on failure).
fn prepare(
    files: &Files<'_>,
    p: &Paths,
    work: &Path,
    change: &Rotation,
) -> std::result::Result<bool, (&'static str, bool)> {
    let mut moved = false;
    prepare_staged(files, p, work, change, &mut moved).map_err(|error| (error, moved))?;
    Ok(moved)
}

fn prepare_staged(files: &Files<'_>, p: &Paths, work: &Path, change: &Rotation, moved: &mut bool) -> Result<()> {
    files.directory(work, ROOT, 0o700)?;
    probe_exchange(files, work)?;
    let backup = work.join("backup");
    files.directory(&backup, ROOT, 0o700)?;
    for name in DIGESTS {
        let original = p.work.join(name);
        if files::exists(&original)? {
            files.copy(files.trusted_file(&original)?, &backup.join(name), ROOT, 0o600)?;
        }
    }
    if change.operation == Operation::Update {
        *moved = files.move_in(&change.candidate, &work.join(layout::NEXT), ROOT, 0o755)?;
        if files::digest(files.trusted_file(&work.join(layout::NEXT))?)? != change.digest {
            return Err("candidate changed while staging");
        }
    }
    files.write(&work.join(DIGESTS[0]), change.digest.as_bytes(), ROOT, 0o600)?;
    if let Some((_, digest, _)) = &change.retain {
        files.write(&work.join(DIGESTS[1]), digest.as_bytes(), ROOT, 0o600)?;
    }
    Ok(())
}

/// Refuses before any slot moves when `/data` cannot swap two names atomically.
fn probe_exchange(files: &Files<'_>, work: &Path) -> Result<()> {
    let (first, second) = (work.join("probe.a"), work.join("probe.b"));
    files.write(&first, b"a", ROOT, 0o600)?;
    files.write(&second, b"b", ROOT, 0o600)?;
    let swapped = files::exchange(&first, &second)
        .and_then(|()| files::read_text(files.trusted_file(&first)?, 1))
        .is_ok_and(|text| text == "b");
    files::remove(&first)?;
    files::remove(&second)?;
    swapped
        .then_some(())
        .ok_or("data filesystem cannot exchange paths atomically")
}

/// Puts a candidate moved in by prepare back into its stage.
fn return_candidate(work: &Path, change: &Rotation, moved: bool) -> Result<()> {
    let next = work.join(layout::NEXT);
    if moved && files::exists(&next)? && !files::exists(&change.candidate)? {
        files::rename(&next, &change.candidate)?;
    }
    Ok(())
}

/// The rotation directory, the planned slot moves and those already applied.
struct Slots<'a> {
    work: &'a Path,
    plan: Vec<Move<'a>>,
    done: Vec<Move<'a>>,
}

fn commit(
    files: &Files<'_>,
    ops: &mut impl Lifecycle,
    p: &Paths,
    active: &Receipt,
    change: &Rotation,
    slots: &mut Slots<'_>,
) -> Result<()> {
    let _pending = begin(files, p, active, change.operation, Step::Rotation)?;
    for step in slots.plan.clone() {
        step.apply()?;
        slots.done.push(step);
    }
    for name in DIGESTS {
        fault()?;
        let path = p.work.join(name);
        let staged = slots.work.join(name);
        if files::exists(&staged)? {
            files::rename(&staged, &path)?;
        } else {
            files::remove(&path)?;
        }
    }
    fault()?;
    ops.step(Step::Rotation, false)?;
    let mut receipt = active.clone();
    receipt.operation = change.operation;
    receipt.current_release = Some(change.version.clone());
    receipt.previous_release = change.retain.as_ref().map(|(_, _, version)| version.clone());
    save(files, p, &receipt)
}

fn restore(files: &Files<'_>, p: &Paths, active: &Receipt, slots: &Slots<'_>) -> Result<()> {
    let mut restoring = active.clone();
    restoring.phase = super::Phase::Restoring;
    restoring.in_flight = Some(Step::Rotation);
    save(files, p, &restoring)?;
    for step in slots.done.iter().rev() {
        step.undo()?;
    }
    for name in DIGESTS {
        let prior = slots.work.join("backup").join(name);
        if files::exists(&prior)? {
            files::rename(&prior, &p.work.join(name))?;
        } else {
            files::remove(&p.work.join(name))?;
        }
    }
    files::remove(&p.bin.join(layout::NEXT))?;
    save(files, p, active)
}

#[cfg(all(test, target_os = "linux"))]
pub(in crate::install) mod faults {
    use std::cell::Cell;

    thread_local! {
        /// Steps left before the seeded fault; `None` disables it.
        static LEFT: Cell<Option<usize>> = const { Cell::new(None) };
        /// `true` panics (a crash: nothing restores), `false` returns an error.
        static CRASH: Cell<bool> = const { Cell::new(false) };
    }

    pub(in crate::install) fn seed(after: Option<usize>, crash: bool) {
        LEFT.with(|left| left.set(after));
        CRASH.with(|value| value.set(crash));
    }

    pub(super) fn hit() -> echo_boot::Result<()> {
        let fire = LEFT.with(|left| match left.get() {
            Some(0) => {
                left.set(None);
                true
            }
            Some(count) => {
                left.set(Some(count - 1));
                false
            }
            None => false,
        });
        if !fire {
            return Ok(());
        }
        assert!(!CRASH.with(Cell::get), "seeded rotation crash");
        Err("seeded rotation fault")
    }
}

pub(super) fn fault() -> Result<()> {
    #[cfg(all(test, target_os = "linux"))]
    faults::hit()?;
    Ok(())
}
