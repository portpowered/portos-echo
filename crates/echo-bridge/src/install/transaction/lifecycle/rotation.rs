use std::path::{Path, PathBuf};

use echo_boot::Slot;

use crate::screen_apk;

use super::{
    Files, Lifecycle, Operation, Outcome, Paths, ROOT, Receipt, Result, Step, begin, files, layout, park,
    payload::Release, save, selection, slot,
};

const ITEMS: [(&str, u32); 4] = [
    (layout::CURRENT, 0o755),
    (layout::PREVIOUS, 0o755),
    ("current.sha256", 0o600),
    ("previous.sha256", 0o600),
];

pub(super) fn update(
    files: &Files<'_>,
    ops: &mut impl Lifecycle,
    p: &Paths,
    active: &Receipt,
    stage: &str,
) -> Result<Outcome> {
    let stage = files.path(stage);
    let candidate = stage.join("bin/echo-bridge");
    let release = Release::verify(files, &stage, &candidate)?;
    let digest = files::digest(files.trusted_file(&candidate)?)?;
    let current = slot(files, p, layout::CURRENT)?;
    let selected = selection(files, &current)?;
    check_assets(files, p, &stage, &release)?;
    if active.current_release.as_deref() == Some(&release.version) {
        return if digest == current && selected == Some((Slot::Current, true)) {
            Ok(Outcome::Unchanged(release.version))
        } else {
            Err("requested version is not the stable installed release")
        };
    }
    let Some((good, true)) = selected else {
        return Err("no stable A2 release to retain");
    };
    let good_digest = slot(files, p, good.name())?;
    if digest == current || digest == good_digest {
        return Err("different release has an identical executable");
    }
    let good_version = match good {
        Slot::Current => active.current_release.clone(),
        Slot::Previous => active.previous_release.clone(),
    }
    .ok_or("missing stable release version")?;
    if release.native {
        let signer = slot_signer(files, &candidate)?;
        require_signer(signer, slot_signer(files, &p.bin.join(good.name()))?)?;
        check_installed_signer(files, ops, signer)?;
    }
    let rotation = Rotation {
        candidate,
        digest,
        version: release.version,
        retain: Some((good, good_digest, good_version)),
        operation: Operation::Update,
    };
    rotate(files, ops, p, active, &rotation)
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
    rotate(files, ops, p, active, &rotation)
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

fn rotate(
    files: &Files<'_>,
    ops: &mut impl Lifecycle,
    p: &Paths,
    active: &Receipt,
    change: &Rotation,
) -> Result<Outcome> {
    let work = p.work.join("rotation");
    park(files, ops)?;
    if let Err(error) = prepare(files, p, &work, change) {
        files::remove(&work)?;
        ops.resume(files)?;
        return Err(error);
    }
    if let Err(error) = commit(files, ops, p, &work, active, change) {
        restore(files, p, &work, active)
            .and_then(|()| ops.resume(files))
            .map_err(|_| "slot restoration incomplete; retain installer recovery record")?;
        return Err(error);
    }
    files::remove(&work)?;
    // The supervisor follows the release that already ran: the retained one
    // after an update, the restored one after a rollback. Its earlier file
    // goes with its last link. A failure here keeps the earlier supervisor,
    // which is still a whole release.
    let boot = if change.retain.is_some() {
        layout::PREVIOUS
    } else {
        layout::CURRENT
    };
    let _ = files::link_boot(&p.bin, boot);
    Ok(Outcome::Rotated(change.version.clone()))
}

fn item(p: &Paths, index: usize) -> PathBuf {
    let (name, mode) = ITEMS[index];
    if mode == 0o755 {
        p.bin.join(name)
    } else {
        p.work.join(name)
    }
}

fn prepare(files: &Files<'_>, p: &Paths, work: &Path, change: &Rotation) -> Result<()> {
    files.directory(work, ROOT, 0o700)?;
    let backup = work.join("backup");
    files.directory(&backup, ROOT, 0o700)?;
    for (index, (name, mode)) in ITEMS.into_iter().enumerate() {
        let original = item(p, index);
        if files::exists(&original)? {
            files.copy(files.trusted_file(&original)?, &backup.join(name), ROOT, mode)?;
        }
    }
    files.copy(
        files.trusted_file(&change.candidate)?,
        &work.join(layout::NEXT),
        ROOT,
        0o755,
    )?;
    if files::digest(files.trusted_file(&work.join(layout::NEXT))?)? != change.digest {
        return Err("candidate changed while staging");
    }
    files.write(&work.join("current.sha256"), change.digest.as_bytes(), ROOT, 0o600)?;
    if let Some((slot, digest, _)) = &change.retain {
        files.copy(
            files.trusted_file(&backup.join(slot.name()))?,
            &work.join(layout::PREVIOUS),
            ROOT,
            0o755,
        )?;
        files.write(&work.join("previous.sha256"), digest.as_bytes(), ROOT, 0o600)?;
    }
    Ok(())
}

fn commit(
    files: &Files<'_>,
    ops: &mut impl Lifecycle,
    p: &Paths,
    work: &Path,
    active: &Receipt,
    change: &Rotation,
) -> Result<()> {
    let _pending = begin(files, p, active, change.operation, Step::Rotation)?;
    let next = p.bin.join(layout::NEXT);
    files::rename(&work.join(layout::NEXT), &next)?;
    files::rename(&next, &p.bin.join(layout::CURRENT))?;
    for (index, (name, _)) in ITEMS.into_iter().enumerate().skip(1) {
        let path = item(p, index);
        let staged = work.join(name);
        if files::exists(&staged)? {
            files::rename(&staged, &path)?;
        } else {
            files::remove(&path)?;
        }
    }
    ops.step(Step::Rotation, false)?;
    let mut receipt = active.clone();
    receipt.operation = change.operation;
    receipt.current_release = Some(change.version.clone());
    receipt.previous_release = change.retain.as_ref().map(|(_, _, version)| version.clone());
    save(files, p, &receipt)
}

fn restore(files: &Files<'_>, p: &Paths, work: &Path, active: &Receipt) -> Result<()> {
    let mut restoring = active.clone();
    restoring.phase = super::Phase::Restoring;
    restoring.in_flight = Some(Step::Rotation);
    save(files, p, &restoring)?;
    for (index, (name, _)) in ITEMS.into_iter().enumerate() {
        let prior = work.join("backup").join(name);
        if files::exists(&prior)? {
            files::rename(&prior, &item(p, index))?;
        } else {
            files::remove(&item(p, index))?;
        }
    }
    files::remove(&p.bin.join(layout::NEXT))?;
    save(files, p, active)?;
    files::remove(work)
}
