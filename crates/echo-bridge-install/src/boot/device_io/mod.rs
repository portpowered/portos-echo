mod saved;

use std::{collections::BTreeSet, fs, io::Write, path::PathBuf, time::Duration};

use echo_boot::{
    Result,
    alexa::{
        CLOSED_COMPONENTS, Journal, KEPT_WHEN_PERSISTENT, NEEDED_WHEN_KEPT, PACKAGES, PackageState, SETTINGS,
        component_name,
    },
    apps::{self, ComponentState, PackageDump},
    layout,
};
use tokio::runtime::{Builder, Runtime};

use self::saved::Restored;
use super::{command_io, firewall_io::FirewallIo, layout_io};

// A `pm` JVM on an Echo Show 5 at load 10 to 15 reached 10 s; killed then, it may already have changed the state.
const ANDROID_LIMIT: Duration = Duration::from_secs(30);
// Room for every Amazon package of a Fire OS image (about 130 on an Echo Show 5) and the settings.
const JOURNAL_LIMIT: u64 = 64 * 1024;
const PERMISSIONS: &str = "/system/etc/permissions";
const SAVED: &str = "/data/system/users/0";
// A one-package `dumpsys package` lists every intent filter of the package; Android's own Settings has hundreds.
const DUMP_LIMIT: u64 = 1024 * 1024;
const COMPONENT_STAGE: &str = "change Android component state";
const PACKAGE_STAGE: &str = "read Alexa package state";

pub(super) struct DeviceIo {
    pub(super) commands: FirewallIo,
    pub(super) runtime: Runtime,
    pub(super) journal: PathBuf,
    pub(super) apk: PathBuf,
    /// Android's permissions directory, whose `<library>` entries name shared-library APKs.
    pub(super) permissions: PathBuf,
    /// User 0's system directory, where Android saves package and settings state late ([`echo_boot::saved`]).
    pub(super) saved: PathBuf,
    /// Waits between reads of the saved state: a sleep on the device, a fake clock's step in tests.
    pub(super) pause: Box<dyn Fn(Duration)>,
}

impl DeviceIo {
    pub(super) fn open() -> Result<Self> {
        Ok(Self {
            commands: FirewallIo::default(),
            runtime: Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| "open device service runtime")?,
            journal: layout_io::boot_state()?.join(layout::ALEXA_STATE),
            apk: layout_io::legacy_apk(),
            permissions: PathBuf::from(PERMISSIONS),
            saved: PathBuf::from(SAVED),
            pause: Box::new(std::thread::sleep),
        })
    }

    pub(super) fn prepare(
        &self,
        apk: Result<Option<Vec<u8>>>,
        first: bool,
        mut log: impl FnMut(&'static str),
    ) -> Result<()> {
        let mut handed_back = Vec::new();
        if first && let Err(stage) = self.take_over(&mut handed_back, &mut log) {
            log(stage);
        }
        let screen = self.prepare_screen(apk, &mut log);
        // After the screen, which must not wait for a hundred package changes.
        if first && let Err(stage) = self.close_apps(&mut handed_back, &mut log) {
            log(stage);
        }
        // Once, last: Android saves a hand-back about 10 s later, and only a saved one is forgotten.
        if let Err(stage) = self.forget_saved(handed_back, &mut log) {
            log(stage);
        }
        screen
    }

    pub(super) fn command(&self, name: &str, args: &[&str], stage: &'static str) -> Result<String> {
        let tool = self.commands.find(name)?.ok_or(stage)?;
        command_io::run_bounded(&self.runtime, &tool, args, None, stage, ANDROID_LIMIT)
    }

    fn load(&self) -> Result<Option<Journal>> {
        layout_io::read_journal(&self.journal, JOURNAL_LIMIT)?
            .map(|bytes| Journal::decode(&bytes))
            .transpose()
    }

    fn save(&self, journal: &Journal) -> Result<()> {
        let bytes = journal.encode()?;
        if bytes.len() as u64 > JOURNAL_LIMIT {
            return Err("Alexa journal too large");
        }
        layout_io::write_journal(&self.journal, &bytes)
    }

    fn take_over(&self, handed_back: &mut Vec<Restored>, log: &mut impl FnMut(&'static str)) -> Result<()> {
        let mut journal = self.load()?.unwrap_or_default();
        if let Err(stage) = self.disable_alexa(&mut journal, handed_back, log) {
            log(stage);
        }
        for &(package, class) in CLOSED_COMPONENTS {
            if let Err(stage) = self.close_component(&mut journal, package, class, handed_back) {
                log(stage);
            }
        }
        if journal.wifi_diagnostics_restore_pending != Some(true) {
            journal.wifi_diagnostics_restore_pending = Some(true);
            self.save(&journal)?;
        }
        self.wifi_diagnostics(false)
    }

    fn disable_alexa(
        &self,
        journal: &mut Journal,
        handed_back: &mut Vec<Restored>,
        log: &mut impl FnMut(&'static str),
    ) -> Result<()> {
        let enabled = self.command(
            "pm",
            &["list", "packages", "--user", "0", "-e"],
            "list enabled Alexa packages",
        )?;
        for &name in PACKAGES {
            // A kept package an earlier takeover disabled is no longer listed; it is handed back.
            let journaled = KEPT_WHEN_PERSISTENT.contains(&name) && journal.packages.contains_key(name);
            if (listed(&enabled, name) || journaled)
                && let Err(stage) = self.disable_package(journal, name, handed_back)
            {
                log(stage);
            }
        }
        for &(namespace, key, wanted) in SETTINGS {
            if let Err(stage) = self.apply_setting(journal, namespace, key, wanted) {
                log(stage);
            }
        }
        Ok(())
    }

    fn disable_package(&self, journal: &mut Journal, name: &str, handed_back: &mut Vec<Restored>) -> Result<()> {
        let dump = self.package(name)?;
        if dump.persistent && KEPT_WHEN_PERSISTENT.contains(&name) {
            return self.hand_back(journal, name, handed_back);
        }
        self.disable(journal, name, dump.state)
    }

    /// Closes every other Amazon app `echo_boot::apps` lets go (owner, 2026-12-19). `pm disable-user` also
    /// stops it: the whole-package `PACKAGE_CHANGED` without `DONT_KILL_APP` makes `ActivityManager` kill its
    /// processes. A journaled app the rule now keeps is handed back, so widening the keep rules repairs a device.
    fn close_apps(&self, handed_back: &mut Vec<Restored>, log: &mut impl FnMut(&'static str)) -> Result<()> {
        let mut journal = self.load()?.unwrap_or_default();
        let enabled = self.command(
            "pm",
            &["list", "packages", "--user", "0", "-e"],
            "list enabled Amazon apps",
        )?;
        let names: BTreeSet<String> = enabled
            .lines()
            .filter_map(|line| line.strip_prefix("package:"))
            .filter(|name| apps::candidate(name))
            .map(str::to_owned)
            .chain(
                journal
                    .packages
                    .keys()
                    .filter(|name| !PACKAGES.contains(&name.as_str()))
                    .cloned(),
            )
            .collect();
        let libraries = self.library_files();
        let needed = self.needed_by_kept();
        for name in names {
            let dump = self.package(&name);
            let result = dump.and_then(|dump| {
                if apps::closes(&name, &dump, &libraries) && !needed.contains(&name.as_str()) {
                    self.disable(&mut journal, &name, dump.state)
                } else {
                    self.hand_back(&journal, &name, handed_back)
                }
            });
            if let Err(stage) = result {
                log(stage);
            }
        }
        Ok(())
    }

    /// Journals the state of an enabled component, then disables it for user 0 (`pm disable`; Android 7.1 drops
    /// `disable-user` for a component). A missing package, or a component someone else disabled, is left alone.
    fn close_component(
        &self,
        journal: &mut Journal,
        package: &str,
        class: &str,
        unchanged: &mut Vec<Restored>,
    ) -> Result<()> {
        let previous = match self.component(package, class)? {
            None | Some(ComponentState::Disabled) => return Ok(()),
            Some(ComponentState::Default) => PackageState::Default,
            Some(ComponentState::Enabled) => PackageState::Enabled,
        };
        let name = component_name(package, class);
        let previous = *journal.components.entry(name.clone()).or_insert(previous);
        self.save(journal)?;
        let changed = self.command("pm", &["disable", "--user", "0", &name], COMPONENT_STAGE);
        if self.component(package, class)? == Some(ComponentState::Disabled) {
            return Ok(());
        }
        // `pm` killed at its bound may have reached Android anyway, so the entry stays until `prepare` sees the
        // component unchanged both in memory and on disk; restoring an unchanged one is a no-op.
        unchanged.push(Restored::Unchanged(name, previous));
        match changed {
            // `pm` fails without a change where the package has no such class: boards without this one.
            Err(_) => Ok(()),
            Ok(_) => Err(COMPONENT_STAGE),
        }
    }

    /// Returns a journaled component to its saved state. One already there, such as a class that never existed
    /// on this board, takes no `pm` run.
    fn restore_component(&self, name: &str, previous: PackageState) -> Result<()> {
        let (package, class) = name.split_once('/').ok_or(COMPONENT_STAGE)?;
        let (wanted, action) = match previous {
            PackageState::Default => (ComponentState::Default, "default-state"),
            PackageState::Enabled => (ComponentState::Enabled, "enable"),
        };
        if self.component(package, class)?.is_none_or(|state| state == wanted) {
            return Ok(());
        }
        self.command("pm", &[action, "--user", "0", name], COMPONENT_STAGE)?;
        (self.component(package, class)? == Some(wanted))
            .then_some(())
            .ok_or(COMPONENT_STAGE)
    }

    /// User 0's state of `class`, or none if `package` is not installed.
    fn component(&self, package: &str, class: &str) -> Result<Option<ComponentState>> {
        Ok(self.installed(package)?.map(|dump| dump.component(class)))
    }

    /// What the persistent packages the takeover keeps need left open. An unreadable state keeps it too: a
    /// wrong close crash-loops the kept app, a wrong keep costs one idle service.
    fn needed_by_kept(&self) -> Vec<&'static str> {
        NEEDED_WHEN_KEPT
            .iter()
            .filter(|(kept, _)| self.package(kept).ok().is_none_or(|dump| dump.persistent))
            .map(|&(_, needed)| needed)
            .collect()
    }

    /// The `file=` paths of the permissions directory's `<library>` entries; unreadable files name none.
    fn library_files(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.permissions) else {
            return Vec::new();
        };
        entries
            .filter_map(|entry| fs::read_to_string(entry.ok()?.path()).ok())
            .flat_map(|xml| apps::library_files(&xml).map(str::to_owned).collect::<Vec<_>>())
            .collect()
    }

    /// Journals the original state of an enabled package, then disables it for user 0.
    fn disable(&self, journal: &mut Journal, name: &str, state: u8) -> Result<()> {
        let previous = match state {
            0 => PackageState::Default,
            1 => PackageState::Enabled,
            _ => return Ok(()),
        };
        journal.packages.entry(name.to_owned()).or_insert(previous);
        self.save(journal)?;
        self.change_package(name, "disable-user", 3)
    }

    /// Returns a package the takeover now keeps to the state an earlier takeover journaled. Its entry stays
    /// until `prepare` sees the state saved.
    fn hand_back(&self, journal: &Journal, name: &str, handed_back: &mut Vec<Restored>) -> Result<()> {
        let Some(&previous) = journal.packages.get(name) else {
            return Ok(());
        };
        self.restore_package(name, previous)?;
        handed_back.push(Restored::Package(name.to_owned(), previous));
        Ok(())
    }

    fn restore_package(&self, name: &str, previous: PackageState) -> Result<()> {
        match previous {
            PackageState::Default => self.change_package(name, "default-state", 0),
            PackageState::Enabled => self.change_package(name, "enable", 1),
        }
    }

    fn package_state(&self, name: &str) -> Result<u8> {
        Ok(self.package(name)?.state)
    }

    fn package(&self, name: &str) -> Result<PackageDump> {
        self.installed(name)?.ok_or(PACKAGE_STAGE)
    }

    /// The package's dump, or none when it has no user 0 state: not installed.
    fn installed(&self, name: &str) -> Result<Option<PackageDump>> {
        let tool = self.commands.find("dumpsys")?.ok_or(PACKAGE_STAGE)?;
        let args = ["package", name];
        let dump = command_io::run_large(&self.runtime, &tool, &args, PACKAGE_STAGE, ANDROID_LIMIT, DUMP_LIMIT)?;
        Ok(PackageDump::parse(&dump))
    }

    fn change_package(&self, name: &str, action: &str, expected: u8) -> Result<()> {
        const STAGE: &str = "change Alexa package state";
        self.command("pm", &[action, "--user", "0", name], STAGE)?;
        (self.package_state(name)? == expected).then_some(()).ok_or(STAGE)
    }

    fn apply_setting(&self, journal: &mut Journal, namespace: &str, key: &str, wanted: &str) -> Result<()> {
        let previous = self.setting(namespace, key)?;
        if previous.as_deref() == Some(wanted) {
            return Ok(());
        }
        journal.remember_setting(namespace, key, previous);
        self.save(journal)?;
        self.change_setting(namespace, key, Some(wanted))
    }

    fn setting(&self, namespace: &str, key: &str) -> Result<Option<String>> {
        const STAGE: &str = "read Alexa-related Android setting";
        let output = self.command("settings", &["--user", "0", "get", namespace, key], STAGE)?;
        let value = output.strip_suffix('\n').ok_or(STAGE)?;
        if value != "null" {
            return Ok(Some(value.to_owned()));
        }
        let values = self.command("settings", &["--user", "0", "list", namespace], STAGE)?;
        Ok(values
            .lines()
            .filter_map(|line| line.split_once('='))
            .find_map(|(name, value)| (name == key).then(|| value.to_owned())))
    }

    fn change_setting(&self, namespace: &str, key: &str, previous: Option<&str>) -> Result<()> {
        const STAGE: &str = "change Alexa-related Android setting";
        let mut args = vec![
            "--user",
            "0",
            if previous.is_some() { "put" } else { "delete" },
            namespace,
            key,
        ];
        args.extend(previous);
        self.command("settings", &args, STAGE)?;
        (self.setting(namespace, key)?.as_deref() == previous)
            .then_some(())
            .ok_or(STAGE)
    }

    /// Restores every journaled state. An entry is forgotten once Android has saved its state, so a reboot
    /// right after leaves the journal to redo it; one not saved in time fails the restore.
    pub(super) fn restore(&self, mut log: impl FnMut(&'static str)) -> Result<()> {
        let Some(journal) = self.load()? else {
            return Ok(());
        };
        let (pending, mut failed) = self.restore_all(&journal, &mut log)?;
        failed |= !self.forget_saved(pending, &mut log)?;
        if failed {
            return Err("Alexa restore incomplete");
        }
        let mut journal = self.load()?.unwrap_or_default();
        if journal.wifi_diagnostics_restore_pending == Some(true) {
            self.wifi_diagnostics(true)?;
            journal.wifi_diagnostics_restore_pending = Some(false);
            self.save(&journal)?;
        }
        Ok(())
    }

    /// Restores each entry of `journal`; returns those restored but not yet seen saved, and whether any failed.
    /// What Android saves meanwhile, about every 10 s, is forgotten as it goes, so a restore cut short at its
    /// deadline keeps its progress.
    fn restore_all(&self, journal: &Journal, log: &mut impl FnMut(&'static str)) -> Result<(Vec<Restored>, bool)> {
        let packages = journal.packages.iter().map(|(name, &previous)| {
            (
                self.restore_package(name, previous),
                Restored::Package(name.clone(), previous),
            )
        });
        let components = journal.components.iter().map(|(name, &previous)| {
            (
                self.restore_component(name, previous),
                Restored::Component(name.clone(), previous),
            )
        });
        let settings = journal.settings.iter().map(|entry| {
            let restored = self.change_setting(&entry.namespace, &entry.key, entry.previous.as_deref());
            let (namespace, key, previous) = (entry.namespace.clone(), entry.key.clone(), entry.previous.clone());
            (
                restored,
                Restored::Setting {
                    namespace,
                    key,
                    previous,
                },
            )
        });
        let (mut pending, mut failed) = (Vec::new(), false);
        for (result, entry) in packages.chain(components).chain(settings) {
            match result {
                Ok(()) => pending.push(entry),
                Err(stage) => {
                    log(stage);
                    failed = true;
                }
            }
            self.forget_saved_now(&mut pending)?;
        }
        Ok((pending, failed))
    }

    fn wifi_diagnostics(&self, enabled: bool) -> Result<()> {
        const STAGE: &str = "set Echo Wi-Fi diagnostics";
        let value = if enabled { "true" } else { "false" };
        let output = self.command(
            "am",
            &[
                "broadcast",
                "--user",
                "0",
                "-a",
                "com.amazon.android.service.wifidiags.SET_ENABLEWIFIDIAGS",
                "--ez",
                "val",
                value,
            ],
            STAGE,
        )?;
        output
            .lines()
            .any(|line| line.starts_with("Broadcast completed:"))
            .then_some(())
            .ok_or(STAGE)
    }
}

fn listed(output: &str, name: &str) -> bool {
    output.lines().any(|line| line.strip_prefix("package:") == Some(name))
}

pub(super) fn log(stage: &'static str) {
    let _ = writeln!(std::io::stderr(), "echo-bridge boot: {stage}");
}
