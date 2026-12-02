use std::{fs, path::PathBuf};

use super::super::{Mounts, Phase, Service, Volume, effects::mount, payload::ASSETS};
use super::{
    Files, Lifecycle, Operation, Outcome, Paths, ROOT, Receipt, Result, Step, begin, checkpoint, files, handback,
    layout, park, parked_path, save,
};
use crate::install::host;

const A2: [&str; 2] = ["portos_echo", "portos_echo_fw"];

struct Retirement {
    work: PathBuf,
    fork: bool,
    handback: bool,
    mounts: Mounts,
    a2_services: [Service; 2],
    onboarding_park: bool,
}

pub(super) fn run(
    files: &Files<'_>,
    ops: &mut impl Lifecycle,
    p: &Paths,
    active: &Receipt,
    handback: bool,
    purge: bool,
    record_boot: bool,
) -> Result<Outcome> {
    let _account = host::lock_existing_account(files, &p.work)?;
    let onboarding_park = files::exists(&parked_path(files))?;
    if onboarding_park {
        // Boot writes a selection before starting a child. A fresh install
        // parked before its first start has no selection or rotation receipt.
        if active.operation != Operation::Install
            || files::exists(&p.bin.join(layout::BOOT_STATE).join(layout::SELECTION))?
        {
            return Err("supervisor already parked");
        }
        ops.verify_onboarding_park(files)?;
    }
    let work = p.work.join("retirement");
    let retirement = Retirement {
        work,
        fork: active.fork.hook_present,
        handback,
        mounts: Mounts {
            system_readonly: ops.readonly(Volume::System)?,
            vendor_readonly: ops.readonly(Volume::Vendor)?,
        },
        a2_services: [ops.service(A2[0])?, ops.service(A2[1])?],
        onboarding_park,
    };
    if !onboarding_park {
        park(files, ops)?;
    }
    if let Err(error) = retirement.prepare(files, p, record_boot) {
        files::remove(&retirement.work)?;
        retirement.release_park(files, ops)?;
        return Err(error);
    }
    let first = if handback { Step::Handback } else { Step::BootServices };
    let operation = if handback {
        Operation::Rollback
    } else {
        Operation::Uninstall
    };
    let mut pending = match begin(files, p, active, operation, first) {
        Ok(pending) => pending,
        Err(failure) => {
            files::remove(&retirement.work)?;
            retirement.release_park(files, ops)?;
            return Err(failure);
        }
    };
    pending.purge = purge;
    if let Err(error) = retirement.switch(files, ops, p, &mut pending) {
        retirement
            .restore(files, ops, p, active, pending)
            .map_err(|_| "restoration incomplete; retain installer recovery record")?;
        return Err(error);
    }
    ops.restore_boot_effects(files)
        .and_then(|()| checkpoint(files, ops, p, &mut pending, Step::Retire))
        .map_err(|_| "retirement incomplete; retain installer recovery record")?;
    Ok(Outcome::RebootToRetire)
}

impl Retirement {
    fn prepare(&self, files: &Files<'_>, p: &Paths, record_boot: bool) -> Result<()> {
        files.trusted_file(&p.policy)?;
        files.directory(&self.work, ROOT, 0o700)?;
        if record_boot {
            files.write(&self.work.join("boot-id"), boot_id(files)?.as_bytes(), ROOT, 0o600)?;
        }
        record_preimage(files, &self.work.join("policy.sha256"), &p.saved_policy)?;
        if self.fork {
            record_preimage(files, &self.work.join("hook.sha256"), &p.saved_hook)?;
        }
        if self.handback {
            handback::prepare(files, &p.work, &self.work)?;
        }
        Ok(())
    }

    fn switch(&self, files: &Files<'_>, ops: &mut impl Lifecycle, p: &Paths, pending: &mut Receipt) -> Result<()> {
        if self.handback {
            handback::publish(files, &self.work)?;
            checkpoint(files, ops, p, pending, Step::BootServices)?;
        }
        for (name, state) in A2.into_iter().zip(self.a2_services) {
            if state == Service::Running {
                ops.set_service(name, Service::Stopped)?;
            }
        }
        checkpoint(files, ops, p, pending, Step::InitHook)?;
        switch_hook(ops, p, self.fork)?;
        checkpoint(files, ops, p, pending, Step::Policy)?;
        switch_policy(ops, p)?;
        checkpoint(files, ops, p, pending, Step::Mounts)?;
        self.restore_mounts(ops)?;
        checkpoint(files, ops, p, pending, Step::BootEffects)
    }

    fn restore(
        &self,
        files: &Files<'_>,
        ops: &mut impl Lifecycle,
        p: &Paths,
        active: &Receipt,
        mut pending: Receipt,
    ) -> Result<()> {
        pending.phase = Phase::Restoring;
        save(files, p, &pending)?;
        let began = |step| pending.completed.contains(&step) || pending.in_flight == Some(step);
        if began(Step::Policy) {
            restore_a2_policy(ops, p)?;
        }
        if began(Step::InitHook) {
            restore_a2_hook(ops, p, self.fork)?;
        }
        self.restore_mounts(ops)?;
        if began(Step::Handback) {
            handback::restore(files, &self.work)?;
        }
        if began(Step::BootServices) {
            for (name, state) in A2.into_iter().zip(self.a2_services) {
                if state == Service::Running && ops.service(name)? != state {
                    ops.set_service(name, state)?;
                }
            }
        }
        files::remove(&self.work)?;
        self.release_park(files, ops)?;
        save(files, p, active)
    }

    fn release_park(&self, files: &Files<'_>, ops: &mut impl Lifecycle) -> Result<()> {
        if !self.onboarding_park {
            ops.resume(files)?;
        }
        Ok(())
    }

    fn restore_mounts(&self, ops: &mut impl Lifecycle) -> Result<()> {
        let system = mount(ops, Volume::System, self.mounts.system_readonly);
        let vendor = mount(ops, Volume::Vendor, self.mounts.vendor_readonly);
        system.and(vendor)
    }
}

pub(super) fn finish(
    files: &Files<'_>,
    ops: &mut impl Lifecycle,
    p: &Paths,
    pending: &Receipt,
    require_boot_record: bool,
) -> Result<()> {
    let for_rollback = pending.operation == Operation::Rollback;
    let mut steps = vec![
        Step::BootServices,
        Step::InitHook,
        Step::Policy,
        Step::Mounts,
        Step::BootEffects,
    ];
    if for_rollback {
        steps.insert(0, Step::Handback);
    }
    if pending.version != 1
        || pending.phase != Phase::Applying
        || pending.in_flight != Some(Step::Retire)
        || pending.completed != steps
        || (!for_rollback && pending.operation != Operation::Uninstall)
        || (for_rollback && (pending.purge || !pending.fork.hook_present))
    {
        return Err("no verified retirement to finish");
    }
    let work = p.work.join("retirement");
    verify_reboot(files, &work, require_boot_record)?;
    check_restoration(files, ops, p, &work, pending)?;
    finish_owned_files(files, ops, p, pending)
}

fn check_restoration(
    files: &Files<'_>,
    ops: &mut impl Lifecycle,
    p: &Paths,
    work: &std::path::Path,
    pending: &Receipt,
) -> Result<()> {
    if files::exists(&p.hook)?
        || files::exists(&p.legacy_hook)? != pending.fork.hook_present
        || ops.service(A2[0])? != Service::Absent
        || ops.service(A2[1])? != Service::Absent
    {
        return Err("reboot into the restored install before finishing");
    }
    verify_preimage(files, &work.join("policy.sha256"), &p.policy)?;
    if pending.fork.hook_present {
        verify_preimage(files, &work.join("hook.sha256"), &p.legacy_hook)?;
        super::super::effects::set_fork(ops, pending.fork.services, true)?;
    }
    Ok(())
}

fn verify_reboot(files: &Files<'_>, work: &std::path::Path, required: bool) -> Result<()> {
    let record = work.join("boot-id");
    if !files::exists(&record)? {
        return if required {
            Err("finish retirement with the native installer")
        } else {
            Ok(())
        };
    }
    let previous = files::read_text(files.trusted_file(&record)?, 36)?;
    if valid_boot_id(&previous)? == boot_id(files)? {
        return Err("reboot into the restored install before finishing");
    }
    Ok(())
}

fn boot_id(files: &Files<'_>) -> Result<String> {
    let raw = fs::read_to_string(files.path("/proc/sys/kernel/random/boot_id")).map_err(|_| "read boot identity")?;
    valid_boot_id(raw.trim()).map(str::to_owned)
}

fn valid_boot_id(id: &str) -> Result<&str> {
    if id.len() != 36 || !id.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b'-') {
        return Err("invalid boot identity");
    }
    Ok(id)
}

fn finish_owned_files(files: &Files<'_>, ops: &mut impl Lifecycle, p: &Paths, pending: &Receipt) -> Result<()> {
    let mounts = [ops.readonly(Volume::System)?, ops.readonly(Volume::Vendor)?];
    let cleanup = clear_system_backups(ops, p, pending.fork.hook_present);
    let system = mount(ops, Volume::System, mounts[0]);
    let vendor = mount(ops, Volume::Vendor, mounts[1]);
    cleanup.and(system).and(vendor)?;
    ops.step(Step::Retire, false)?;
    ops.resume(files)?;
    files::remove(&p.root.join(layout::PRIVATE).join(layout::RUN).join(layout::FINISHED))?;
    if pending.purge {
        for name in [layout::PRIVATE, layout::HOME] {
            files::remove(&p.root.join(name))?;
        }
    }
    for name in [layout::BOOT_STATE, layout::CURRENT, layout::PREVIOUS]
        .into_iter()
        .chain(ASSETS.iter().map(|(_, name, _)| *name))
    {
        files::remove(&p.bin.join(name))?;
    }
    files::remove(&p.bin.join(layout::BOOT))?;
    files::remove(&p.work)
}

fn record_preimage(files: &Files<'_>, record: &std::path::Path, original: &std::path::Path) -> Result<()> {
    let digest = files::digest(files.trusted_file(original)?)?;
    files.write(record, digest.as_bytes(), ROOT, 0o600)
}

fn verify_preimage(files: &Files<'_>, record: &std::path::Path, restored: &std::path::Path) -> Result<()> {
    let expected = files::read_text(files.trusted_file(record)?, 64)?;
    if files::digest(files.trusted_file(restored)?)? == expected {
        Ok(())
    } else {
        Err("restored install preimage changed")
    }
}

fn switch_hook(ops: &mut impl Lifecycle, p: &Paths, fork: bool) -> Result<()> {
    mount(ops, Volume::System, false)?;
    let retired = p.hook.with_extension("retiring");
    if files::exists(&retired)? {
        return Err("conflicting hook restoration paths");
    }
    if fork {
        fs::hard_link(&p.hook, &retired).map_err(|_| "save A2 init hook")?;
        files::open_dir(p.hook.parent().ok_or("missing init directory")?)?
            .sync_all()
            .map_err(|_| "sync A2 init hook")?;
        files::rename(&p.hook, &p.legacy_hook)?;
        files::rename(&p.saved_hook, &p.legacy_hook)
    } else {
        files::rename(&p.hook, &retired)
    }
}

fn restore_a2_hook(ops: &mut impl Lifecycle, p: &Paths, fork: bool) -> Result<()> {
    let retired = p.hook.with_extension("retiring");
    mount(ops, Volume::System, false)?;
    if files::exists(&p.hook)? {
        return files::remove(&retired);
    }
    if fork {
        if files::exists(&p.saved_hook)? {
            files::rename(&p.legacy_hook, &p.hook)?;
            return files::remove(&retired);
        }
        files::rename(&p.legacy_hook, &p.saved_hook)?;
    }
    files::rename(&retired, &p.hook)
}

fn switch_policy(ops: &mut impl Lifecycle, p: &Paths) -> Result<()> {
    mount(ops, Volume::Vendor, false)?;
    let retired = p.saved_policy.with_file_name("a2.saved");
    fs::hard_link(&p.policy, &retired).map_err(|_| "save A2 policy")?;
    files::open_dir(retired.parent().ok_or("missing vendor backup directory")?)?
        .sync_all()
        .map_err(|_| "sync A2 policy backup")?;
    files::rename(&p.saved_policy, &p.policy)
}

fn restore_a2_policy(ops: &mut impl Lifecycle, p: &Paths) -> Result<()> {
    mount(ops, Volume::Vendor, false)?;
    let retired = p.saved_policy.with_file_name("a2.saved");
    if files::exists(&retired)? {
        if files::exists(&p.saved_policy)? {
            files::remove(&retired)?;
        } else {
            files::rename(&p.policy, &p.saved_policy)?;
            files::rename(&retired, &p.policy)?;
        }
    }
    Ok(())
}

fn clear_system_backups(ops: &mut impl Lifecycle, p: &Paths, fork: bool) -> Result<()> {
    mount(ops, Volume::System, false)?;
    files::remove(&p.hook.with_extension("retiring"))?;
    let [system, vendor] = p.backup_directories()?;
    if fork {
        files::remove_empty_directory(system)?;
    }
    mount(ops, Volume::Vendor, false)?;
    files::remove(&p.saved_policy.with_file_name("a2.saved"))?;
    files::remove_empty_directory(vendor)
}
