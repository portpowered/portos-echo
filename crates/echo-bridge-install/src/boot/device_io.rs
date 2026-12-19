use std::{io::Write, path::PathBuf, time::Duration};

use echo_boot::{
    Result,
    alexa::{Journal, KEPT_WHEN_PERSISTENT, PACKAGES, PackageState, SETTINGS},
    layout,
};
use tokio::runtime::{Builder, Runtime};

use super::{command_io, firewall_io::FirewallIo, layout_io};

const ANDROID_LIMIT: Duration = Duration::from_secs(10);
const JOURNAL_LIMIT: u64 = 16 * 1024;

pub(super) struct DeviceIo {
    pub(super) commands: FirewallIo,
    pub(super) runtime: Runtime,
    pub(super) journal: PathBuf,
    pub(super) apk: PathBuf,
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
        self.prepare_screen(apk, log)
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
        let (state, persistent) = self.package(name)?;
        if persistent && KEPT_WHEN_PERSISTENT.contains(&name) {
            return self.hand_back(journal, name);
        }
        let previous = match state {
            0 => PackageState::Default,
            1 => PackageState::Enabled,
            _ => return Ok(()),
        };
        journal.packages.entry(name.to_owned()).or_insert(previous);
        self.save(journal)?;
        self.change_package(name, "disable-user", 3)
    }

    /// Returns a kept persistent package to the state an earlier takeover journaled, then forgets it.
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
        Ok(self.package(name)?.0)
    }

    /// The user 0 enabled state and whether the package carries the `PERSISTENT` flag.
    fn package(&self, name: &str) -> Result<(u8, bool)> {
        const STAGE: &str = "read Alexa package state";
        let dump = self.command("dumpsys", &["package", name], STAGE)?;
        let user = dump
            .lines()
            .find_map(|line| line.trim_start().strip_prefix("User 0:"))
            .ok_or(STAGE)?;
        let state = user
            .split_ascii_whitespace()
            .find_map(|part| part.strip_prefix("enabled="))
            .and_then(|value| value.parse().ok())
            .filter(|state| *state <= 4)
            .ok_or(STAGE)?;
        let persistent = dump
            .lines()
            .filter_map(|line| line.trim_start().strip_prefix("pkgFlags=["))
            .any(|flags| flags.split_ascii_whitespace().any(|flag| flag == "PERSISTENT"));
        Ok((state, persistent))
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
