use std::{path::Path, time::Duration};

use echo_boot::{Selection, Slot};
use echo_core_api::{Clock, SystemClock};

use super::{
    Files, Operation, Paths, Phase, ROOT, RebootFailure, Receipt, Result, Service, Step, System, files, layout,
    payload,
    receipt::{self, read_active, save, slot},
};
use crate::install::Action;

mod handback;
mod retire;
pub(in crate::install) mod retired;
pub(super) use handback::record_fork_data;
mod rotation;
#[cfg(all(test, target_os = "linux"))]
pub(in crate::install) use rotation::faults;

/// The A2 supervisor's init service (`bin/boot boot run`).
pub(in crate::install) const SUPERVISOR_SERVICE: &str = "portos_echo";
/// The time a committed rotation spends reading the releases into the page cache.
const WARM: Duration = Duration::from_secs(20);
/// Init's A2 services in restart order: the firewall writer (`bin/boot boot
/// firewall`) first, so the supervisor resumes against the new rules.
const BOOT_SERVICES: [&str; 2] = ["portos_echo_fw", SUPERVISOR_SERVICE];

pub(in crate::install) trait Lifecycle: System {
    fn installed_screen_signer(&self, files: &Files<'_>) -> Result<Option<[u8; 32]>>;
    fn park(&mut self, files: &Files<'_>) -> Result<()>;
    fn verify_onboarding_park(&mut self, files: &Files<'_>) -> Result<()>;
    fn resume(&mut self, files: &Files<'_>) -> Result<()>;
    fn restore_boot_effects(&mut self, files: &Files<'_>) -> Result<()>;
    /// Reads a release file once, until `deadline` on the monotonic clock, so
    /// the supervisor's next launch finds it cached. Returns the bytes read.
    fn warm(&mut self, path: &Path, deadline: Duration) -> u64 {
        files::warm(path, deadline, || SystemClock.now().monotonic)
    }
    /// Restarts a running init service so it runs the file its fixed command
    /// names now. Init on the device restarts in one step.
    fn restart_service(&mut self, name: &'static str) -> Result<()> {
        self.set_service(name, Service::Stopped)?;
        self.set_service(name, Service::Running)
    }
}

enum Outcome {
    Rotated(String),
    Unchanged(String),
    RebootToRetire,
    Retired,
}

impl Outcome {
    fn host_reply(self) -> String {
        match self {
            Self::Rotated(version) => format!("parked {version}"),
            Self::Unchanged(version) => format!("unchanged {version}"),
            Self::RebootToRetire => "reboot to finish retirement".to_owned(),
            Self::Retired => "retired".to_owned(),
        }
    }
}

pub(in crate::install) fn run(files: &Files<'_>, ops: &mut impl Lifecycle, action: Action<'_>) -> Result<String> {
    run_mode(files, ops, action, None)
}

pub(in crate::install) fn run_public(
    files: &Files<'_>,
    ops: &mut impl Lifecycle,
    action: Action<'_>,
    reboot: bool,
) -> Result<String> {
    run_mode(files, ops, action, Some(reboot))
}

fn run_mode(files: &Files<'_>, ops: &mut impl Lifecycle, action: Action<'_>, reboot: Option<bool>) -> Result<String> {
    let lock = files.protected(&files.path("/data/local"))?;
    lock.try_lock().map_err(|_| "installer already running")?;
    let paths = Paths::new(files);
    if matches!(action, Action::FinishRetirement) {
        retire::finish(files, ops, &paths, &receipt::read(files, &paths)?, false)?;
        return Ok(Outcome::Retired.host_reply());
    }
    if reboot.is_some() {
        let pending = receipt::read(files, &paths)?;
        if pending.in_flight == Some(Step::Retire) {
            return finish_public_retirement(files, ops, &paths, action, &pending);
        }
    }
    let outcome = apply(files, ops, action, &paths, reboot.is_some())?;
    if let Some(reboot) = reboot {
        return complete_public(files, ops, outcome, reboot);
    }
    Ok(outcome.host_reply())
}

fn apply(
    files: &Files<'_>,
    ops: &mut impl Lifecycle,
    action: Action<'_>,
    paths: &Paths,
    public: bool,
) -> Result<Outcome> {
    let receipt = read_active(files, paths)?;
    match action {
        Action::Update(stage) => rotation::update(files, ops, paths, &receipt, stage, None),
        Action::Rollback if receipt.previous_release.is_some() => rotation::rollback(files, ops, paths, &receipt),
        Action::Rollback if receipt.fork.hook_present => retire::run(files, ops, paths, &receipt, true, false, public),
        Action::Rollback => Err("no verified rollback target"),
        Action::Uninstall { purge } => retire::run(files, ops, paths, &receipt, false, purge, public),
        Action::FinishRetirement => Err("invalid installer lifecycle"),
    }
}

/// The screen runs in the core role. Its installer runs alongside the current
/// firewall writer and must not restart that writer while the slots are parked.
pub(in crate::install) fn from_screen(
    files: &Files<'_>,
    ops: &mut impl Lifecycle,
    stage: &str,
    signed: &echo_screen_server::ota::Release,
) -> Result<()> {
    let lock = files.protected(&files.path("/data/local"))?;
    lock.try_lock().map_err(|_| "busy")?;
    let paths = Paths::new(files);
    let active = read_active(files, &paths)?;
    let current = active.current_release.as_deref().ok_or("incompatible")?;
    if !signed.newer_than(current)? {
        return Err("version_changed");
    }
    let outcome = rotation::update(files, ops, &paths, &active, stage, Some(&signed.version))?;
    if !matches!(outcome, Outcome::Rotated(_)) {
        return Err("version_changed");
    }
    // The previous supervisor can run the new core even if init refuses
    // a refresh. Always release the park after a committed rotation.
    let _ = ops.restart_service(SUPERVISOR_SERVICE);
    ops.resume(files).map_err(|_| "restart")
}

/// No binary hashing on a status poll. The writer fully verifies both slots
/// under the exclusive installer lock before a rotation.
pub(in crate::install) fn screen_status(files: &Files<'_>) -> Result<echo_screen_server::screen_updates::Status> {
    let paths = Paths::new(files);
    let receipt = receipt::read(files, &paths)?;
    let current = files::read_text(files.trusted_file(&paths.work.join("current.sha256"))?, 64)?;
    let (slot, ready) = selection(files, &current)?.unwrap_or((Slot::Current, false));
    let (running, _) = receipt.versions(slot);
    let phase = match (slot, ready, receipt.operation) {
        (Slot::Previous, _, _) => "rolled_back",
        (_, false, _) => "restarting",
        (_, true, Operation::Update) => "updated",
        _ => "idle",
    };
    Ok(echo_screen_server::screen_updates::Status {
        phase: phase.into(),
        installed: Some(running.ok_or("incompatible")?.into()),
        available: None,
        bytes: None,
        error: None,
    })
}

fn finish_public_retirement(
    files: &Files<'_>,
    ops: &mut impl Lifecycle,
    paths: &Paths,
    action: Action<'_>,
    pending: &Receipt,
) -> Result<String> {
    match action {
        Action::Rollback if pending.operation == Operation::Rollback => (),
        Action::Uninstall { purge } if pending.operation == Operation::Uninstall && purge == pending.purge => (),
        _ => return Err("repeat the same install command to finish retirement"),
    }
    retire::finish(files, ops, paths, pending, true)?;
    Ok(Outcome::Retired.host_reply())
}

fn complete_public(files: &Files<'_>, ops: &mut impl Lifecycle, outcome: Outcome, reboot: bool) -> Result<String> {
    if matches!(outcome, Outcome::RebootToRetire) {
        return Err(if reboot {
            match ops.reboot() {
                Ok(()) => "retirement pending. After reboot, repeat the same install command.",
                Err(RebootFailure::Rejected(_)) => {
                    "retirement pending. Reboot request failed. Reboot manually, then repeat the same install command."
                }
                Err(RebootFailure::Unknown) => {
                    "retirement pending. Verify the reboot, then repeat the same install command."
                }
            }
        } else {
            "retirement pending. Reboot, then repeat the same install command."
        });
    }
    if matches!(outcome, Outcome::Rotated(_)) {
        ops.resume(files)?;
        if reboot {
            ops.reboot().map_err(|failure| match failure {
                RebootFailure::Rejected(message) => message,
                RebootFailure::Unknown => "reboot outcome unknown; inspect installer receipt",
            })?;
        }
    }
    match outcome {
        Outcome::Rotated(version) => Ok(format!("promoted {version}")),
        outcome => Ok(outcome.host_reply()),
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

/// The slot boot selected for the installed `current` digest and whether the
/// release is stable: boot's proven record names it, or the journal shows no
/// attempt in progress and no failed tries. `None` when there is no journal
/// or it names another `current`. Status reports a running core only on a
/// stable slot; an update decides what it retains in `rotation`.
///
/// Supervisors from 2026-12-23 open no attempt for a proven release, so its
/// journal reads stable at any time. Older ones open one at every core start;
/// the proven record, which they never write, cannot help there, and the
/// journal alone still decides (ADR 0039, try accounting).
pub(in crate::install) fn selection(files: &Files<'_>, current: &str) -> Result<Option<(Slot, bool)>> {
    let state = files.path(layout::ROOT).join(layout::BIN).join(layout::BOOT_STATE);
    let path = state.join(layout::SELECTION);
    if !files::exists(&path)? {
        return Ok(None);
    }
    let document = files::read_text(files.trusted_file(&path)?, 1024)?;
    let selection = Selection::decode(document.as_bytes())?;
    let generation: BootGeneration = serde_json::from_str(&document).map_err(|_| "invalid boot generation")?;
    let proven = selection.slot() == Slot::Current && proven_names(files, &state.join(layout::PROVEN), current);
    Ok((generation.current_sha256 == current).then_some((
        selection.slot(),
        proven || (!generation.attempt_in_progress && selection.failed_tries() == 0),
    )))
}

/// Whether boot's proven record names `current`. Read leniently, as boot
/// reads it: anything unreadable names nothing.
fn proven_names(files: &Files<'_>, path: &Path, current: &str) -> bool {
    files
        .trusted_file(path)
        .and_then(|file| files::read_text(file, 64))
        .is_ok_and(|digest| digest == current)
}

// Read the boot journal without rewriting its selection or attempts.
#[derive(serde::Deserialize)]
struct BootGeneration {
    current_sha256: String,
    attempt_in_progress: bool,
}

/// Restarts the running A2 services while the supervisor is parked. Init
/// starts them only at boot, so each still runs the file `bin/boot` named
/// then, which a later rotation may have freed. Restarted, the supervisor runs
/// the release `bin/boot` links now and the writer hands its rules to
/// `bin/current` (ADR 0039, writer follows current). Callers run it after a
/// committed rotation and after any config it writes. The first failure stops
/// here and keeps the supervisor that already ran; the rotation stays.
fn restart_boot_services(ops: &mut impl Lifecycle) -> Result<()> {
    for name in BOOT_SERVICES {
        if ops.service(name)? == Service::Running {
            ops.restart_service(name)?;
        }
    }
    Ok(())
}

/// The supervisor launches each role through `bin/boot` and then runs
/// `bin/current`. On the Echo Show 5 (slow eMMC, ~1 GB RAM) a cold first launch
/// after an update missed the 2 s admit deadline of supervisors before
/// 2026-12-19 three times, and boot fell back; once cached, the same release
/// started. `bin/boot` is the previous release's supervisor, so the update that
/// lengthens that deadline still runs the short one. Callers read both here,
/// `bin/boot` first, after a committed rotation and before anything resumes
/// the supervisor. A slow or failed read only leaves the rest cold.
fn warm_releases(ops: &mut impl Lifecycle, p: &Paths) {
    let deadline = SystemClock.now().monotonic + WARM;
    for name in [layout::BOOT, layout::CURRENT] {
        ops.warm(&p.bin.join(name), deadline);
    }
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
