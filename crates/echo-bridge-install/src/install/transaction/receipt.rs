use echo_boot::Slot;

use super::{Files, HOOK, Paths, Phase, ROOT, Receipt, Result, STEPS, files, layout, payload};

pub(super) fn save(files: &Files<'_>, p: &Paths, receipt: &Receipt) -> Result<()> {
    let encoded = serde_json::to_vec(receipt).map_err(|_| "encode install receipt")?;
    let temporary = p.work.join("receipt.new");
    files::remove(&temporary)?;
    files.write(&temporary, &encoded, ROOT, 0o600)?;
    files::rename(&temporary, &p.work.join("receipt.json"))
}

pub(super) fn read(files: &Files<'_>, p: &Paths) -> Result<Receipt> {
    if files::mode(
        &files
            .protected(&p.work)?
            .metadata()
            .map_err(|_| "inspect install receipt directory")?,
    ) != 0o700
    {
        return Err("unsafe installer receipt directory");
    }
    let Ok(file) = files.trusted_file(&p.work.join("receipt.json")) else {
        return Err("install recovery pending; retain installer recovery record");
    };
    let raw = files::read_text(file, 4096)?;
    serde_json::from_str(&raw).map_err(|_| "invalid install receipt")
}

pub(super) fn read_active(files: &Files<'_>, p: &Paths) -> Result<Receipt> {
    read_owned(files, p, |hook| hook == HOOK)
}

/// Reads a whole active install whose init hook text `owned` accepts.
pub(super) fn read_owned(files: &Files<'_>, p: &Paths, owned: impl FnOnce(&str) -> bool) -> Result<Receipt> {
    let receipt = read(files, p)?;
    if receipt.version != 1
        || receipt.purge
        || receipt.phase != Phase::Active
        || receipt.in_flight.is_some()
        || receipt.completed != STEPS
        || receipt.operation == super::Operation::Uninstall
        || receipt
            .previous_release
            .as_deref()
            .is_some_and(|value| !payload::valid_version(value))
        || !receipt.current_release.as_deref().is_some_and(payload::valid_version)
    {
        return Err("install recovery pending; retain installer recovery record");
    }
    for pending in [
        p.work.join("rotation"),
        p.work.join("retirement"),
        p.work.join(super::repair::WORK),
        p.bin.join(layout::NEXT),
    ] {
        if files::exists(&pending)? {
            return Err("incomplete installer lifecycle; retain installer recovery record");
        }
    }
    let hook = files::read_text(files.trusted_file(&p.hook)?, 4096)?;
    slot(files, p, layout::CURRENT)?;
    // A2 keeps a policy preimage only where it patched the vendor policy.
    let patched = receipt.policy == super::Owner::Vendor;
    if !owned(&hook)
        || files::exists(&p.legacy_hook)?
        || files::exists(&p.saved_policy)? != patched
        || files::exists(&p.saved_hook)? != receipt.fork.hook_present
    {
        return Err("conflicting active install ownership");
    }
    if patched {
        files.trusted_file(&p.saved_policy)?;
    }
    if receipt.fork.hook_present {
        files.trusted_file(&p.saved_hook)?;
    }
    if receipt.previous_release.is_some() {
        slot(files, p, layout::PREVIOUS)?;
    } else if files::exists(&p.bin.join(layout::PREVIOUS))? || files::exists(&p.work.join("previous.sha256"))? {
        return Err("unrecorded previous release");
    }
    Ok(receipt)
}

pub(super) fn slot(files: &Files<'_>, p: &Paths, name: &str) -> Result<String> {
    let expected = files::read_text(files.trusted_file(&p.work.join(format!("{name}.sha256")))?, 64)?;
    let file = files.trusted_file(&p.bin.join(name))?;
    if files::mode(&file.metadata().map_err(|_| "inspect installed release")?) != 0o755
        || files::digest(file)? != expected
    {
        return Err("unverified installed release");
    }
    Ok(expected)
}

pub(in crate::install) fn selected_slot(files: &Files<'_>) -> Result<Slot> {
    let digest = slot(files, &Paths::new(files), layout::CURRENT)?;
    Ok(super::lifecycle::selection(files, &digest)?.map_or(Slot::Current, |(slot, _)| slot))
}

impl Receipt {
    pub(in crate::install) fn versions(&self, selected: Slot) -> (Option<&str>, Option<&str>) {
        let current = self.current_release.as_deref();
        let previous = self.previous_release.as_deref();
        match selected {
            Slot::Current => (current, previous),
            Slot::Previous => (previous, current),
        }
    }
}
