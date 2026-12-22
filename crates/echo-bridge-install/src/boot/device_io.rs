use std::{collections::BTreeSet, fs, io::Write, path::PathBuf, time::Duration};

use echo_boot::{
    Result,
    alexa::{Journal, KEPT_WHEN_PERSISTENT, NEEDED_WHEN_KEPT, PACKAGES, PackageState, SETTINGS},
    apps::{self, PackageDump},
    layout,
};
use tokio::runtime::{Builder, Runtime};

use super::{command_io, firewall_io::FirewallIo, layout_io};

const ANDROID_LIMIT: Duration = Duration::from_secs(10);
// Room for every Amazon package of a Fire OS image (about 130 on an Echo Show 5) and the settings.
const JOURNAL_LIMIT: u64 = 64 * 1024;
const PERMISSIONS: &str = "/system/etc/permissions";

pub(super) struct DeviceIo {
    pub(super) commands: FirewallIo,
    pub(super) runtime: Runtime,
    pub(super) journal: PathBuf,
    pub(super) apk: PathBuf,
    /// Android's permissions directory, whose `<library>` entries name shared-library APKs.
    pub(super) permissions: PathBuf,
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
        })
    }

    pub(super) fn prepare(
        &self,
        apk: Result<Option<Vec<u8>>>,
        first: bool,
        mut log: impl FnMut(&'static str),
    ) -> Result<()> {
        if first && let Err(stage) = self.take_over(&mut log) {
            log(stage);
        }
        let screen = self.prepare_screen(apk, &mut log);
        // After the screen, which must not wait for a hundred package changes.
        if first && let Err(stage) = self.close_apps(&mut log) {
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

    fn take_over(&self, log: &mut impl FnMut(&'static str)) -> Result<()> {
        let mut journal = self.load()?.unwrap_or_default();
        if let Err(stage) = self.disable_alexa(&mut journal, log) {
            log(stage);
        }
        if journal.wifi_diagnostics_restore_pending != Some(true) {
            journal.wifi_diagnostics_restore_pending = Some(true);
            self.save(&journal)?;
        }
        self.wifi_diagnostics(false)
    }

    fn disable_alexa(&self, journal: &mut Journal, log: &mut impl FnMut(&'static str)) -> Result<()> {
        let enabled = self.command(
            "pm",
            &["list", "packages", "--user", "0", "-e"],
            "list enabled Alexa packages",
        )?;
        for &name in PACKAGES {
            // A kept package an earlier takeover disabled is no longer listed; it is handed back.
            let journaled = KEPT_WHEN_PERSISTENT.contains(&name) && journal.packages.contains_key(name);
            if (listed(&enabled, name) || journaled)
                && let Err(stage) = self.disable_package(journal, name)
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

    fn disable_package(&self, journal: &mut Journal, name: &str) -> Result<()> {
        let dump = self.package(name)?;
        if dump.persistent && KEPT_WHEN_PERSISTENT.contains(&name) {
            return self.hand_back(journal, name);
        }
        self.disable(journal, name, dump.state)
    }

    /// Closes every other Amazon app `echo_boot::apps` lets go (owner, 2026-12-19). `pm disable-user` also
    /// stops it: the whole-package `PACKAGE_CHANGED` without `DONT_KILL_APP` makes `ActivityManager` kill its
    /// processes. A journaled app the rule now keeps is handed back, so widening the keep rules repairs a device.
    fn close_apps(&self, log: &mut impl FnMut(&'static str)) -> Result<()> {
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
                    self.hand_back(&mut journal, &name)
                }
            });
            if let Err(stage) = result {
                log(stage);
            }
        }
        Ok(())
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

    /// Returns a package the takeover now keeps to the state an earlier takeover journaled, then forgets it.
    fn hand_back(&self, journal: &mut Journal, name: &str) -> Result<()> {
        let Some(&previous) = journal.packages.get(name) else {
            return Ok(());
        };
        self.restore_package(name, previous)?;
        journal.packages.remove(name);
        self.save(journal)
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
        const STAGE: &str = "read Alexa package state";
        let dump = self.command("dumpsys", &["package", name], STAGE)?;
        PackageDump::parse(&dump).ok_or(STAGE)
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

    pub(super) fn restore(&self, mut log: impl FnMut(&'static str)) -> Result<()> {
        let Some(mut journal) = self.load()? else {
            return Ok(());
        };
        let mut failed = false;
        for (name, previous) in journal.packages.clone() {
            match self.restore_package(&name, previous) {
                Ok(()) => {
                    journal.packages.remove(&name);
                    self.save(&journal)?;
                }
                Err(stage) => {
                    log(stage);
                    failed = true;
                }
            }
        }
        let mut index = 0;
        while let Some(entry) = journal.settings.get(index) {
            match self.change_setting(&entry.namespace, &entry.key, entry.previous.as_deref()) {
                Ok(()) => {
                    journal.settings.remove(index);
                    self.save(&journal)?;
                }
                Err(stage) => {
                    log(stage);
                    failed = true;
                    index += 1;
                }
            }
        }
        if failed {
            return Err("Alexa restore incomplete");
        }
        if journal.wifi_diagnostics_restore_pending == Some(true) {
            self.wifi_diagnostics(true)?;
            journal.wifi_diagnostics_restore_pending = Some(false);
            self.save(&journal)?;
        }
        Ok(())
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
