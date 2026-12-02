use super::{Files, HOOK, Paths, Phase, ROOT, Receipt, Result, STEPS, files, layout, payload};

pub(super) fn save(files: &Files<'_>, p: &Paths, receipt: &Receipt) -> Result<()> {
    let encoded = serde_json::to_vec(receipt).map_err(|_| "encode install receipt")?;
    let temporary = p.work.join("receipt.new");
    files::remove(&temporary)?;
    files.write(&temporary, &encoded, ROOT, 0o600)?;
    files::rename(&temporary, &p.work.join("receipt.json"))
}

pub(super) fn read_active(files: &Files<'_>, p: &Paths) -> Result<String> {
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
    let receipt: Receipt = serde_json::from_str(&raw).map_err(|_| "invalid install receipt")?;
    if receipt.version != 1
        || receipt.phase != Phase::Active
        || receipt.in_flight.is_some()
        || receipt.completed != STEPS
        || receipt.previous_release.is_some()
        || !receipt.current_release.as_deref().is_some_and(payload::valid_version)
    {
        return Err("install recovery pending; retain installer recovery record");
    }
    let hook = files::read_text(files.trusted_file(&p.hook)?, 4096)?;
    let expected = files::read_text(files.trusted_file(&p.work.join("current.sha256"))?, 64)?;
    let current = files::digest(files.trusted_file(&p.bin.join(layout::CURRENT))?)?;
    if hook != HOOK
        || current != expected
        || files::exists(&p.legacy_hook)?
        || !files::exists(&p.saved_policy)?
        || files::exists(&p.saved_hook)? != receipt.fork.hook_present
    {
        return Err("conflicting active install ownership");
    }
    receipt.current_release.ok_or("missing active release")
}
