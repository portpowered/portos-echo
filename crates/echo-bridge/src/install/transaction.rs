use std::path::{Path, PathBuf};

use echo_boot::{Result, layout};
use serde::{Deserialize, Serialize};

use super::{
    Install,
    files::{self, Files, ROOT},
    payload::{self, ASSETS, Release},
    policy::{self, Tool},
    wake::Wake,
};

mod effects;
pub(super) mod lifecycle;
mod receipt;
pub(in crate::install) mod repair;

use effects::{install_hook, install_policy, restore_hook, restore_mounts, restore_policy, set_fork};
pub(super) use receipt::selected_slot;

const HOOK: &str = "\
service portos_echo_fw /system/bin/sh -c \"exec /data/local/echo/bin/boot boot firewall\"
    disabled
    seclabel u:r:su:s0
on boot
    start portos_echo_fw
service portos_echo /system/bin/sh -c \"exec /data/local/echo/bin/boot boot run\"
    disabled
    seclabel u:r:su:s0
on property:sys.boot_completed=1
    start portos_echo
";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Service {
    Running,
    Stopped,
    Absent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Step {
    Layout,
    WakeAssets,
    PrivateHome,
    Policy,
    Slots,
    ForkServices,
    InitHook,
    Mounts,
    Rotation,
    Handback,
    BootServices,
    BootEffects,
    Retire,
}

const STEPS: [Step; 8] = [
    Step::Layout,
    Step::WakeAssets,
    Step::Policy,
    Step::Slots,
    Step::ForkServices,
    Step::PrivateHome,
    Step::InitHook,
    Step::Mounts,
];

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Applying,
    Active,
    Restoring,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Operation {
    Install,
    Update,
    Rollback,
    Uninstall,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Services {
    hassmic: Service,
    hassmic_fw: Service,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fork {
    hook_present: bool,
    services: Services,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    version: u8,
    phase: Phase,
    operation: Operation,
    in_flight: Option<Step>,
    completed: Vec<Step>,
    pub(super) current_release: Option<String>,
    pub(super) previous_release: Option<String>,
    fork: Fork,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    purge: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Volume {
    System,
    Vendor,
}

#[derive(Clone, Copy)]
pub(super) enum RebootFailure {
    Rejected(&'static str),
    Unknown,
}

pub(super) trait System: Tool {
    fn readonly(&mut self, volume: Volume) -> Result<bool>;
    fn remount(&mut self, volume: Volume, readonly: bool) -> Result<()>;
    fn service(&mut self, name: &'static str) -> Result<Service>;
    fn set_service(&mut self, name: &'static str, state: Service) -> Result<()>;
    fn stop_fork_tree(&mut self) -> Result<()>;
    fn label(&mut self, new: &Path, original: Option<&Path>) -> Result<()>;
    fn reboot(&mut self) -> std::result::Result<(), RebootFailure>;
    fn step(&mut self, step: Step, restoring: bool) -> Result<()>;
}

struct Paths {
    root: PathBuf,
    bin: PathBuf,
    work: PathBuf,
    hook: PathBuf,
    legacy_hook: PathBuf,
    saved_hook: PathBuf,
    /// The A2 hook while retirement waits for its reboot. It stays in the
    /// system backup directory: init loads every regular file directly in its
    /// directory, whatever the name, but never a subdirectory.
    retiring_hook: PathBuf,
    /// Where releases up to 0.2.0 kept the retiring hook, which init loaded.
    stale_retiring_hook: PathBuf,
    policy: PathBuf,
    saved_policy: PathBuf,
    next_policy: PathBuf,
}

impl Paths {
    fn new(files: &Files<'_>) -> Self {
        let root = files.path(layout::ROOT);
        let bin = root.join(layout::BIN);
        Self {
            root,
            work: bin.join(".install"),
            bin,
            hook: files.path("/system/etc/init/portos-echo.rc"),
            legacy_hook: files.path("/system/etc/init/hassmic.rc"),
            saved_hook: files.path("/system/etc/init/.portos-echo/hassmic.saved"),
            retiring_hook: files.path("/system/etc/init/.portos-echo/portos-echo.retiring"),
            stale_retiring_hook: files.path("/system/etc/init/portos-echo.retiring"),
            policy: files.path(policy::PATH),
            saved_policy: files.path("/vendor/etc/selinux/.portos-echo/sepolicy.saved"),
            next_policy: files.path("/vendor/etc/selinux/.portos-echo.sepolicy.next"),
        }
    }

    fn backup_directories(&self) -> Result<[&Path; 2]> {
        let system = self.saved_hook.parent().ok_or("missing system backup directory")?;
        let vendor = self.saved_policy.parent().ok_or("missing vendor backup directory")?;
        Ok([system, vendor])
    }
}

pub(super) fn run(files: &Files<'_>, ops: &mut impl System, input: Install) -> Result<&'static str> {
    let lock = files.protected(&files.path("/data/local"))?;
    lock.try_lock().map_err(|_| "installer already running")?;
    let paths = Paths::new(files);
    let missing = effects::missing_layout(files, &paths)?;
    if files::exists(&paths.work)? {
        return receipt::read_active(files, &paths).map(|_| "unchanged");
    }
    let Install {
        magiskpolicy,
        stage,
        reboot,
        host_stage,
    } = input;
    let stage = stage.ok_or("fresh install requires --stage")?;
    let tool = files.path(magiskpolicy.to_str().ok_or("invalid policy tool path")?);
    ops.verify_policy_tool(files, &tool)?;
    let stage = files.path(stage.to_str().ok_or("invalid stage path")?);
    let next = paths.bin.join(layout::NEXT);
    let candidate = if host_stage {
        if files::exists(&next)? {
            return Err("a staged candidate already exists");
        }
        stage.join("bin/echo-bridge")
    } else {
        next.clone()
    };
    let release = Release::verify(files, &stage, &candidate)?;
    let plan = Plan::inspect(files, ops, &paths, release, host_stage.then_some(candidate))?;
    let result =
        effects::create_layout(files, &missing).and_then(|()| activate(files, ops, &paths, &plan, &tool, reboot));
    if result.is_err() && !files::exists(&paths.work)? {
        for path in missing.into_iter().rev() {
            files::remove_empty_directory(path)?;
        }
    }
    result
}

fn activate(
    files: &Files<'_>,
    ops: &mut impl System,
    paths: &Paths,
    plan: &Plan,
    tool: &Path,
    reboot: bool,
) -> Result<&'static str> {
    let mut receipt = Receipt {
        version: 1,
        phase: Phase::Applying,
        operation: Operation::Install,
        in_flight: None,
        completed: Vec::new(),
        current_release: Some(plan.release.version.clone()),
        previous_release: None,
        fork: plan.fork,
        purge: false,
    };
    let outcome = apply(files, ops, paths, plan, &mut receipt, tool);
    if let Err(failed) = outcome {
        if undo(files, ops, paths, plan, &mut receipt).is_err() {
            return Err("install restoration incomplete; retain installer recovery record");
        }
        return Err(failed);
    }
    if reboot {
        match ops.reboot() {
            Err(RebootFailure::Rejected(failed)) => {
                undo(files, ops, paths, plan, &mut receipt)
                    .map_err(|_| "install restoration incomplete; retain installer recovery record")?;
                return Err(failed);
            }
            Err(RebootFailure::Unknown) => return Err("reboot outcome unknown; inspect active installer receipt"),
            Ok(()) => (),
        }
    }
    Ok("installed")
}

struct Plan {
    fork: Fork,
    release: Release,
    staged_candidate: Option<PathBuf>,
    wake: Wake,
    mounts: Mounts,
    private_missing: bool,
    home_missing: bool,
}

struct Mounts {
    system_readonly: bool,
    vendor_readonly: bool,
}

impl Plan {
    fn inspect(
        files: &Files<'_>,
        ops: &mut impl System,
        paths: &Paths,
        release: Release,
        staged_candidate: Option<PathBuf>,
    ) -> Result<Self> {
        paths.check_fresh()?;
        files.protected(paths.hook.parent().ok_or("missing init hook directory")?)?;
        files.trusted_file(&paths.policy)?;
        let fork = Fork::inspect(files, ops, paths)?;
        let private = paths.root.join(layout::PRIVATE);
        let home = paths.root.join(layout::HOME);
        let private_missing = !files::exists(&private)?;
        let home_missing = !files::exists(&home)?;
        if !private_missing {
            payload::validate_retained_private(files, &private)?;
        }
        if !home_missing {
            payload::validate_retained_home(files, &home)?;
        }
        Ok(Self {
            fork,
            release,
            staged_candidate,
            wake: Wake::plan(files)?,
            mounts: Mounts {
                system_readonly: ops.readonly(Volume::System)?,
                vendor_readonly: ops.readonly(Volume::Vendor)?,
            },
            private_missing,
            home_missing,
        })
    }
}

impl Paths {
    fn check_fresh(&self) -> Result<()> {
        let [system_backup, vendor_backup] = self.backup_directories()?;
        for path in [
            self.hook.clone(),
            self.hook.with_extension("new"),
            self.stale_retiring_hook.clone(),
            self.next_policy.clone(),
            system_backup.to_path_buf(),
            vendor_backup.to_path_buf(),
            self.bin.join(layout::BOOT),
            self.bin.join(layout::CURRENT),
            self.bin.join(layout::PREVIOUS),
            self.bin.join(layout::BOOT_STATE),
        ]
        .into_iter()
        .chain(Release::owned_names().map(|name| self.bin.join(name)))
        {
            if files::exists(&path)? {
                return Err("conflicting install ownership");
            }
        }
        Ok(())
    }
}

impl Fork {
    fn inspect(files: &Files<'_>, ops: &mut impl System, paths: &Paths) -> Result<Self> {
        let hook_present = files::exists(&paths.legacy_hook)?;
        if hook_present {
            let hook = files::read_text(files.trusted_file(&paths.legacy_hook)?, 16 * 1024)?;
            if !["hassmic", "hassmic_fw"].iter().all(|name| {
                hook.lines()
                    .any(|line| line.starts_with(&format!("service {name} /system/bin/sh /system/hassmic/boot.sh ")))
            }) {
                return Err("unrecognized legacy init hook");
            }
        }
        let services = Services {
            hassmic: ops.service("hassmic")?,
            hassmic_fw: ops.service("hassmic_fw")?,
        };
        if !hook_present
            && !matches!(
                services,
                Services {
                    hassmic: Service::Absent,
                    hassmic_fw: Service::Absent
                }
            )
        {
            return Err("legacy services have no owned init hook");
        }
        Ok(Self { hook_present, services })
    }
}

fn apply(
    files: &Files<'_>,
    ops: &mut impl System,
    paths: &Paths,
    plan: &Plan,
    receipt: &mut Receipt,
    tool: &Path,
) -> Result<()> {
    files.directory(&paths.work, ROOT, 0o700)?;
    for step in STEPS {
        receipt.in_flight = Some(step);
        receipt::save(files, paths, receipt)?;
        apply_step(files, ops, paths, plan, tool, step)?;
        ops.step(step, false)?;
        receipt.completed.push(step);
        receipt.in_flight = None;
        receipt::save(files, paths, receipt)?;
    }
    receipt.phase = Phase::Active;
    receipt::save(files, paths, receipt)
}

fn apply_step(files: &Files<'_>, ops: &mut impl System, p: &Paths, plan: &Plan, tool: &Path, step: Step) -> Result<()> {
    match step {
        Step::Layout => files.directory(&p.bin.join(layout::BOOT_STATE), ROOT, 0o700),
        Step::WakeAssets => plan.wake.apply(files, &p.work.join("wake-model")),
        Step::PrivateHome => {
            payload::prepare_private(files, &plan.release, &p.work, &p.root.join(layout::PRIVATE))?;
            payload::prepare_home(files, &p.work, &p.root.join(layout::HOME))?;
            for (name, missing) in [
                (layout::PRIVATE, plan.private_missing),
                (layout::HOME, plan.home_missing),
            ] {
                if missing {
                    files::rename(&p.work.join(name), &p.root.join(name))?;
                }
            }
            Ok(())
        }
        Step::Policy => install_policy(files, ops, p, tool),
        Step::Slots => promote(files, p, plan),
        Step::ForkServices => {
            set_fork(ops, plan.fork.services, false)?;
            if plan.fork.hook_present {
                lifecycle::record_fork_data(files, &p.work)?;
            }
            Ok(())
        }
        Step::InitHook => install_hook(files, ops, p, plan.fork.hook_present),
        Step::Mounts => restore_mounts(ops, plan),
        _ => Err("invalid activation step"),
    }
}

fn promote(files: &Files<'_>, p: &Paths, plan: &Plan) -> Result<()> {
    let next = p.bin.join(layout::NEXT);
    if let Some(candidate) = &plan.staged_candidate {
        files.copy(files.trusted_file(candidate)?, &p.work.join(layout::NEXT), ROOT, 0o755)?;
        files::rename(&p.work.join(layout::NEXT), &next)?;
    }
    // Hash before `prepare_slots` gives `next` its second link.
    let digest = files::digest(files.trusted_file(&next)?)?;
    plan.release.prepare_slots(files, &p.work, &next)?;
    files.write(&p.work.join("current.sha256"), digest.as_bytes(), ROOT, 0o600)?;
    for name in plan
        .release
        .assets()
        .iter()
        .map(|(_, name, _)| *name)
        .chain([layout::BOOT])
    {
        files::rename(&p.work.join(name), &p.bin.join(name))?;
    }
    files::rename(&next, &p.bin.join(layout::CURRENT))
}

fn undo(files: &Files<'_>, ops: &mut impl System, p: &Paths, plan: &Plan, receipt: &mut Receipt) -> Result<()> {
    receipt.phase = Phase::Restoring;
    if !files::exists(&p.work)? {
        return Ok(());
    }
    let _journal = receipt::save(files, p, receipt);
    let restored = undo_steps(ops, p, plan, receipt);
    let mounts = restore_mounts(ops, plan);
    restored.and(mounts)?;
    files::remove(&p.work)
}

fn undo_steps(ops: &mut impl System, p: &Paths, plan: &Plan, receipt: &Receipt) -> Result<()> {
    let steps = receipt
        .completed
        .iter()
        .copied()
        .chain(receipt.in_flight)
        .collect::<Vec<_>>();
    for step in steps.into_iter().rev() {
        match step {
            Step::Mounts => (),
            Step::InitHook => restore_hook(ops, p)?,
            Step::ForkServices => set_fork(ops, plan.fork.services, true)?,
            Step::Slots => restore_slots(p, plan.staged_candidate.is_some())?,
            Step::Policy => restore_policy(ops, p)?,
            Step::PrivateHome => {
                if plan.home_missing {
                    files::remove(&p.root.join(layout::HOME))?;
                }
                if plan.private_missing {
                    files::remove(&p.root.join(layout::PRIVATE))?;
                }
            }
            Step::WakeAssets => plan.wake.undo()?,
            Step::Layout => files::remove(&p.bin.join(layout::BOOT_STATE))?,
            _ => return Err("invalid activation step"),
        }
        ops.step(step, true)?;
    }
    Ok(())
}

fn restore_slots(p: &Paths, host_stage: bool) -> Result<()> {
    let current = p.bin.join(layout::CURRENT);
    let next = p.bin.join(layout::NEXT);
    if host_stage {
        files::remove(&current)?;
        files::remove(&next)?;
    } else if files::exists(&current)? {
        files::rename(&current, &next)?;
    }
    for name in ASSETS.iter().map(|(_, name, _)| *name).chain([layout::BOOT]) {
        files::remove(&p.bin.join(name))?;
    }
    Ok(())
}

pub(super) fn active_receipt(files: &Files<'_>) -> Result<Receipt> {
    receipt::read_active(files, &Paths::new(files))
}
