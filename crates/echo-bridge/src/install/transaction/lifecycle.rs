use std::path::Path;

use echo_boot::{Selection, Slot};

use super::{
    Files, Operation, Paths, Phase, ROOT, Receipt, Result, Step, System, files, layout, payload,
    receipt::{read_active, save, slot},
};

mod handback;
mod retire;
pub(super) use handback::record_fork_data;
mod rotation;

pub(in crate::install) trait Lifecycle: System {
    fn park(&mut self, files: &Files<'_>) -> Result<()>;
    fn resume(&mut self, files: &Files<'_>) -> Result<()>;
    fn restore_boot_effects(&mut self, files: &Files<'_>) -> Result<()>;
}

pub(in crate::install) enum Action<'a> {
    Update(&'a str),
    Rollback,
    Uninstall { purge: bool },
    FinishRetirement,
}

pub(in crate::install) fn run(files: &Files<'_>, ops: &mut impl Lifecycle, action: Action<'_>) -> Result<String> {
    let lock = files.protected(&files.path("/data/local"))?;
    lock.try_lock().map_err(|_| "installer already running")?;
    let paths = Paths::new(files);
    if matches!(action, Action::FinishRetirement) {
        return retire::finish(files, ops, &paths);
    }
    let receipt = read_active(files, &paths)?;
    match action {
        Action::Update(stage) => rotation::update(files, ops, &paths, receipt, stage),
        Action::Rollback if receipt.previous_release.is_some() => rotation::rollback(files, ops, &paths, receipt),
        Action::Rollback if receipt.fork.hook_present => retire::run(files, ops, &paths, receipt, true, false),
        Action::Rollback => Err("no verified rollback target"),
        Action::Uninstall { purge } => retire::run(files, ops, &paths, receipt, false, purge),
        Action::FinishRetirement => Err("invalid installer lifecycle"),
    }
}

fn begin(files: &Files<'_>, p: &Paths, active: &Receipt, operation: Operation, step: Step) -> Result<Receipt> {
    let mut pending = active.clone();
    pending.phase = Phase::Applying;
    pending.operation = operation;
    pending.completed.clear();
    pending.in_flight = Some(step);
    save(files, p, &pending)?;
    Ok(pending)
}

fn checkpoint(files: &Files<'_>, ops: &mut impl System, p: &Paths, pending: &mut Receipt, next: Step) -> Result<()> {
    if let Some(step) = pending.in_flight {
        ops.step(step, false)?;
        pending.completed.push(step);
    }
    pending.in_flight = Some(next);
    save(files, p, pending)
}

pub(in crate::install) fn selection(files: &Files<'_>, current: &str) -> Result<Option<(Slot, bool)>> {
    let path = files
        .path(layout::ROOT)
        .join(layout::BIN)
        .join(layout::BOOT_STATE)
        .join(layout::SELECTION);
    if !files::exists(&path)? {
        return Ok(None);
    }
    let document = files::read_text(files.trusted_file(&path)?, 1024)?;
    let selection = Selection::decode(document.as_bytes())?;
    let generation: BootGeneration = serde_json::from_str(&document).map_err(|_| "invalid boot generation")?;
    Ok((generation.current_sha256 == current).then_some((
        selection.slot(),
        !generation.attempt_in_progress && selection.failed_tries() == 0,
    )))
}

// Read the boot journal without rewriting its selection or attempts.
#[derive(serde::Deserialize)]
struct BootGeneration {
    current_sha256: String,
    attempt_in_progress: bool,
}

fn parked_path(files: &Files<'_>) -> std::path::PathBuf {
    files
        .path(layout::ROOT)
        .join(layout::PRIVATE)
        .join(layout::RUN)
        .join(layout::STOP)
}

fn park(files: &Files<'_>, ops: &mut impl Lifecycle) -> Result<()> {
    if files::exists(&parked_path(files))? {
        return Err("supervisor already parked");
    }
    if let Err(error) = ops.park(files) {
        ops.resume(files)?;
        return Err(error);
    }
    Ok(())
}

fn clean_work(p: &Paths, work: &Path) -> Result<()> {
    if files::exists(&p.bin.join(layout::NEXT))? || files::exists(work)? {
        return Err("incomplete installer lifecycle; retain installer recovery record");
    }
    Ok(())
}
