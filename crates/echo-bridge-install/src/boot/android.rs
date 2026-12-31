use std::{io::Write, net::IpAddr, path::Path, process::Stdio, time::Duration};

use echo_boot::{
    ChildStatus, ClockStatus, Digest, Family, HostOps, Identity, Log, Result, Role, Selection, Slot, Stop,
};
use echo_core_api::{Clock, SystemClock};
use tokio::{
    runtime::{Builder, Runtime},
    signal::unix::{Signal, SignalKind, signal},
};

use super::{
    firewall_io::{self, FirewallIo, WifiProbe},
    jobs::Jobs,
    launcher,
    layout_io::{self, Layout},
    processes::RoleChild,
};

pub(super) struct Android {
    layout: Option<Layout>,
    firewall: FirewallIo,
    wifi: WifiProbe,
    jobs: Jobs,
    device: Option<RoleChild>,
    core: Option<RoleChild>,
    exec: Option<RoleChild>,
    /// Whether the config the core last started with set `[codex.exec]`.
    exec_wanted: bool,
    signals: Runtime,
    interrupt: Signal,
    terminate: Signal,
    shutdown: bool,
}

impl Android {
    pub(super) fn open(supervise: bool) -> Result<Self> {
        let layout = if supervise {
            rustix::process::set_child_subreaper(Some(rustix::process::Pid::INIT))
                .map_err(|_| "enable role descendant reaping")?;
            Some(Layout::open()?)
        } else {
            None
        };
        let signals = Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "open boot signal loop")?;
        let (interrupt, terminate) = {
            let _runtime = signals.enter();
            (signal(SignalKind::interrupt()), signal(SignalKind::terminate()))
        };
        Ok(Self {
            layout,
            firewall: FirewallIo::default(),
            wifi: WifiProbe::default(),
            jobs: Jobs::default(),
            device: None,
            core: None,
            exec: None,
            exec_wanted: false,
            signals,
            interrupt: interrupt.map_err(|_| "watch boot interrupt")?,
            terminate: terminate.map_err(|_| "watch boot termination")?,
            shutdown: false,
        })
    }

    /// Hands the firewall to the writer of `bin/current` while that is another
    /// release than this process (ADR 0039, writer follows current). Init
    /// starts the writer from `bin/boot`, which after an update is the
    /// retained release, one behind `bin/current`.
    /// Returns `true` on shutdown. `false` means this process writes instead:
    /// `bin/current` is this release or fails the slot checks, or its writer
    /// ended, as a crashing release's writer does.
    pub(super) fn follow_current_firewall(&mut self) -> bool {
        let Ok((program, current)) = layout_io::candidate(Slot::Current) else {
            return false;
        };
        if !firewall_io::other_release(&current, Path::new("/proc/self/exe")) {
            return false;
        }
        drop(current);
        self.run_writer(&program)
    }

    /// Runs `program boot firewall` until it ends or this process is asked to
    /// shut down. The child takes the writer lock itself; this process holds
    /// nothing while it runs.
    pub(super) fn run_writer(&mut self, program: &Path) -> bool {
        let mut command = launcher::program(program);
        command.args(["boot", "firewall"]).stdin(Stdio::null());
        let mut command = tokio::process::Command::from(command);
        command.kill_on_drop(true);
        let spawned = {
            let _runtime = self.signals.enter();
            command.spawn()
        };
        let Ok(mut child) = spawned else {
            let _ = writeln!(
                std::io::stderr(),
                "echo-bridge boot: current firewall writer did not start"
            );
            return false;
        };
        let ended = self.signals.block_on(async {
            tokio::select! {
                biased;
                _ = self.interrupt.recv() => None,
                _ = self.terminate.recv() => None,
                status = child.wait() => Some(status),
            }
        });
        let Some(status) = ended else {
            self.shutdown = true;
            let _ = self.signals.block_on(child.kill());
            return true;
        };
        let status = status.map_or_else(|_| "unknown".to_owned(), |status| status.to_string());
        let _ = writeln!(
            std::io::stderr(),
            "echo-bridge boot: current firewall writer ended ({status}); boot writer takes over"
        );
        false
    }

    fn child(&mut self, role: Role) -> &mut Option<RoleChild> {
        match role {
            Role::Device => &mut self.device,
            Role::Core => &mut self.core,
            Role::Exec => &mut self.exec,
        }
    }
}

impl HostOps for Android {
    fn now(&self) -> Duration {
        SystemClock.now().monotonic
    }

    fn sleep(&mut self, duration: Duration) {
        self.shutdown = self.signals.block_on(async {
            tokio::select! {
                _ = self.interrupt.recv() => true,
                _ = self.terminate.recv() => true,
                () = tokio::time::sleep(duration) => false,
            }
        });
    }

    fn shutdown(&self) -> bool {
        self.shutdown
    }

    fn stop_marker(&mut self) -> Result<bool> {
        layout_io::stopped()
    }

    fn acknowledge(&mut self, finished: bool) -> Result<()> {
        let status = launcher::command(if finished { "finish" } else { "resume" })
            .stdin(Stdio::null())
            .status()
            .map_err(|_| "run marker helper")?;
        if status.success() {
            Ok(())
        } else {
            Err("marker helper failed")
        }
    }

    fn candidate(&mut self, slot: Slot) -> Result<Digest> {
        layout_io::digest(slot)
    }

    fn slot_present(&mut self, slot: Slot) -> Result<bool> {
        layout_io::slot_present(slot)
    }

    fn load_selection(&mut self) -> Result<Option<Selection>> {
        self.layout.as_ref().ok_or("supervisor layout unavailable")?.load()
    }

    fn save_selection(&mut self, selection: &Selection) -> Result<()> {
        self.layout
            .as_ref()
            .ok_or("supervisor layout unavailable")?
            .save(selection)
    }

    fn proven(&mut self) -> Option<Digest> {
        self.layout.as_ref()?.proven()
    }

    fn save_proven(&mut self, digest: &Digest) -> Result<()> {
        self.layout
            .as_ref()
            .ok_or("supervisor layout unavailable")?
            .save_proven(digest)
    }

    fn spawn(&mut self, role: Role, slot: Slot, identity: Identity) -> Result<Result<()>> {
        if role == Role::Core {
            self.exec_wanted = layout_io::exec_configured();
        }
        let launched = RoleChild::spawn(role, slot, identity)?;
        Ok(launched.map(|child| *self.child(role) = Some(child)))
    }

    fn observe(&mut self, role: Role) -> Result<ChildStatus> {
        self.child(role).as_ref().ok_or("missing role process")?.observe()
    }

    fn stop(&mut self, role: Role, why: Stop) -> Result<String> {
        let child = self.child(role);
        let status = child.as_mut().ok_or("missing role process")?.stop(why)?;
        *child = None;
        Ok(status)
    }

    fn log(&mut self, entry: Log<'_>) {
        let mut log = std::io::stderr().lock();
        let _ = match entry {
            Log::Start(role, slot) => writeln!(log, "echo-bridge boot: start {} {}", role.name(), slot.name()),
            Log::Exit(role, why, status) => {
                writeln!(log, "echo-bridge boot: exit {} {why:?} status={status}", role.name())
            }
            Log::Fallback { current, previous } => {
                writeln!(
                    log,
                    "echo-bridge boot: fallback current={} previous={}",
                    current.as_str(),
                    previous.as_str()
                )
            }
            Log::NoFallback(current) => writeln!(
                log,
                "echo-bridge boot: no previous release; retrying current={}",
                current.as_str()
            ),
            Log::FirewallReady => writeln!(log, "echo-bridge boot: firewall ready"),
            Log::FirewallUnhealthy(stage) => writeln!(log, "echo-bridge boot: firewall unhealthy: {stage}"),
            Log::DeviceService(stage) => writeln!(log, "echo-bridge boot: {stage}"),
            Log::Network(online) => writeln!(log, "echo-bridge boot: Wi-Fi with resolver={online}"),
        };
    }

    fn resolvers(&mut self) -> Result<Vec<IpAddr>> {
        let resolvers = self.firewall.resolvers(&self.signals)?;
        if self.layout.is_some() {
            self.wifi.last.clone_from(&resolvers);
        }
        Ok(resolvers)
    }

    fn filter(&mut self, family: Family) -> Result<Option<String>> {
        self.firewall.filter(&self.signals, family)
    }

    fn restore_filter(&mut self, family: Family, transaction: &str) -> Result<()> {
        self.firewall.restore(&self.signals, family, transaction)
    }

    fn ipv6_disabled(&mut self, enforce: bool) -> Result<bool> {
        self.firewall.ipv6_disabled(enforce)
    }

    fn holds_udp(&mut self, port: u16, uid: u32) -> Result<bool> {
        self.firewall.holds_udp(port, uid)
    }

    fn usb_adb_only(&mut self, enforce: bool) -> Result<bool> {
        self.firewall.usb_adb_only(&self.signals, enforce)
    }

    fn prepare_device(&mut self, slot: Slot, first: bool) -> Result<()> {
        self.jobs.prepare_device(slot, first)
    }

    fn poll_device(&mut self) -> Result<bool> {
        self.jobs.poll_device()
    }

    fn stop_device(&mut self) -> Result<()> {
        self.wifi.clear();
        self.jobs.stop_device()
    }

    fn network(&mut self) -> Result<Vec<IpAddr>> {
        self.wifi.sample(&self.firewall, &self.signals)
    }

    fn start_clock(&mut self) -> Result<()> {
        self.jobs.start_clock(launcher::command("clock"))
    }

    fn poll_clock(&mut self) -> Result<ClockStatus> {
        self.jobs.poll_clock()
    }

    fn stop_clock(&mut self) -> Result<()> {
        self.jobs.stop_clock()
    }

    fn write_rtc(&mut self) -> Result<()> {
        self.firewall.write_rtc(&self.signals)
    }

    fn exec_enabled(&mut self) -> bool {
        self.exec_wanted
    }
}

/// T3: the firewall service hands the writer to `bin/current`, and takes it
/// back when that writer ends.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt as _, path::Path};

    use echo_boot::HostOps as _;

    use super::{Android, firewall_io};

    fn script(dir: &Path, body: &str) -> std::io::Result<std::path::PathBuf> {
        let path = dir.join("current");
        fs::write(&path, format!("#!/bin/sh\n{body}\n"))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
        Ok(path)
    }

    #[test]
    fn t3_firewall_follows_another_release_and_not_its_own_file() {
        let dir = tempfile::tempdir().unwrap();
        let boot = dir.path().join("boot");
        fs::write(&boot, b"release A").unwrap();
        fs::hard_link(&boot, dir.path().join("previous")).unwrap();
        fs::write(dir.path().join("current"), b"release B").unwrap();
        let open = |name: &str| fs::File::open(dir.path().join(name)).unwrap();
        assert!(firewall_io::other_release(&open("current"), &boot));
        assert!(!firewall_io::other_release(&open("previous"), &boot));
        assert!(!firewall_io::other_release(
            &open("current"),
            &dir.path().join("missing")
        ));
    }

    #[test]
    fn t3_firewall_runs_the_current_writer_with_boot_environment() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("args");
        let body = format!("echo \"$* PATH=$PATH HOME=$HOME\" > '{}'", out.display());
        let mut host = Android::open(false).unwrap();
        assert!(!host.run_writer(&script(dir.path(), &body).unwrap()));
        assert!(!host.shutdown());
        assert_eq!(
            fs::read_to_string(out).unwrap(),
            "boot firewall PATH=/system/bin:/system/xbin:/vendor/bin HOME=\n"
        );
    }

    #[test]
    fn t3_firewall_takes_over_when_the_current_writer_fails() {
        let dir = tempfile::tempdir().unwrap();
        let mut host = Android::open(false).unwrap();
        assert!(!host.run_writer(&script(dir.path(), "exit 3").unwrap()));
        assert!(!host.run_writer(&dir.path().join("missing")));
        assert!(!host.shutdown());
    }

    #[test]
    fn t3_firewall_shutdown_stops_the_current_writer() {
        use rustix::process::{Signal, getpid, kill_process};
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        // Boot's PATH names Android directories, so the host tools go by path.
        let body = format!(
            "echo $$ > '{0}.new' && /bin/mv '{0}.new' '{0}' && exec /bin/sleep 30",
            pid_file.display()
        );
        let program = script(dir.path(), &body).unwrap();
        let mut host = Android::open(false).unwrap();
        let watcher = pid_file.clone();
        let signaller = std::thread::spawn(move || {
            while !watcher.exists() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            kill_process(getpid(), Signal::TERM).unwrap();
        });
        assert!(host.run_writer(&program));
        signaller.join().unwrap();
        assert!(host.shutdown());
        let child = fs::read_to_string(pid_file).unwrap();
        assert!(!Path::new("/proc").join(child.trim()).exists());
    }
}
