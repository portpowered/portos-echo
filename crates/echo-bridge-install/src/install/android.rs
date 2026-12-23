use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use echo_boot::Result;
use echo_core_api::{Clock, SystemClock};
use rustix::{
    fs::{XattrFlags, fchown, fgetxattr, fsetxattr},
    mount::{MountFlags, mount_remount},
    process::{Gid, Uid, geteuid, getuid},
};
use tokio::{
    io::AsyncReadExt,
    process::Command,
    runtime::{Builder, Runtime},
};

use super::{
    Install, Request,
    files::{self, Files, Owner},
    policy::{self, Tool},
    transaction::{self, RebootFailure, Service, Step, System, Volume},
    volume::{self, Kernel, Marks, Mount},
};

mod fork_tree;
pub(super) mod model;

const DEADLINE: Duration = Duration::from_secs(10);
const POLICY_DEADLINE: Duration = Duration::from_secs(30);
// `restore-alexa` runs `pm` and `dumpsys` for each journal entry, each bounded in the boot role, then waits up
// to 15 s for Android to save the restored state. Its deadline grows with the journal: since the takeover closes
// the other Amazon apps it holds about 100 entries, far beyond one fixed 30 s.
const RESTORE_BASE: Duration = Duration::from_secs(45);
const RESTORE_PER_ENTRY: Duration = Duration::from_secs(5);
const ALEXA_JOURNAL: &str = "/data/local/echo/bin/.boot/alexa.json";
const ALEXA_JOURNAL_LIMIT: u64 = 64 * 1024;

pub(super) struct Android {
    runtime: Runtime,
    marks: Marks,
    /// Who owns this model's policy file.
    policy: policy::Owner,
    /// The boot lock, held from parking a supervisor that was not running
    /// until resuming, so init cannot start one in between.
    pub(super) supervisor: Option<File>,
}

/// Puts back any block read-only mark the installer cleared, on every exit.
impl Drop for Android {
    fn drop(&mut self) {
        self.marks.restore_all(&mut Host(&self.runtime));
    }
}

/// The kernel and toybox, as volume remounts use them.
struct Host<'a>(&'a Runtime);

impl Kernel for Host<'_> {
    fn mount(&mut self, volume: Volume) -> Result<Mount> {
        volume::mount_state(volume)
    }

    fn remount(&mut self, target: &str, flags: MountFlags) -> Result<()> {
        mount_remount(target, flags, "").map_err(|_| "remount Echo volume")
    }

    fn marked(&mut self, device: (u32, u32)) -> Result<bool> {
        volume::marked(device)
    }

    fn block_device(&mut self, device: (u32, u32)) -> Result<PathBuf> {
        volume::block_device(device)
    }

    fn set_mark(&mut self, device: &Path, readonly: bool) -> Result<()> {
        let option = Path::new(if readonly { "--setro" } else { "--setrw" });
        command(
            self.0,
            Path::new("/system/bin/blockdev"),
            &[option, device],
            1024,
            DEADLINE,
            "set Echo block device read-only mark",
        )
        .map(drop)
    }
}

pub(super) fn run(request: Request<'_>) -> Result<String> {
    if !(cfg!(target_os = "android") && getuid().is_root() && geteuid().is_root()) {
        return Err("requires Android root");
    }
    let root = Path::new("/");
    let files = Files {
        root,
        root_uid: 0,
        set_owner,
    };
    let boards = match &request {
        Request::Activate(Install {
            untested_board: false, ..
        }) => model::Boards::Tested,
        _ => model::Boards::AndUntested,
    };
    let mut android = Android::open(boards)?;
    match request {
        Request::Activate(input) => transaction::run(&files, &mut android, input).map(str::to_owned),
        Request::Repair(stage) => transaction::repair::run(&files, &mut android, &files.path(stage)).map(str::to_owned),
        Request::Lifecycle(action, reboot) => transaction::lifecycle::run_public(&files, &mut android, action, reboot),
    }
}

/// Stops every fork process; returns how many it signalled.
pub(super) fn stop_fork_tree() -> Result<usize> {
    fork_tree::stop(Path::new("/proc"), &fork_tree::ROOTS, DEADLINE)
}

/// Maps `init.svc.*`. A service init is about to start again counts as
/// running: stopping it stops the restart, and restoring it starts it.
fn service_state(property: &str) -> Result<Service> {
    match property {
        "running" | "restarting" => Ok(Service::Running),
        "stopped" => Ok(Service::Stopped),
        "" => Ok(Service::Absent),
        _ => Err("unknown legacy init service state"),
    }
}

pub(super) fn set_owner(file: &File, Owner(uid, gid): Owner) -> Result<()> {
    fchown(file, Some(Uid::from_raw(uid)), Some(Gid::from_raw(gid))).map_err(|_| "set install ownership")
}

impl Android {
    pub(super) fn open(boards: model::Boards) -> Result<Self> {
        let mut android = Self {
            runtime: Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| "open installer command loop")?,
            marks: Marks::default(),
            policy: policy::Owner::Vendor,
            supervisor: None,
        };
        let owner = model::supported(|key| android.property(key), boards)?;
        android.policy = owner;
        let enforcing = fs::read_to_string("/sys/fs/selinux/enforce").map_err(|_| "inspect SELinux enforcement")?;
        if enforcing.trim() != "1" {
            return Err("A2 requires enforcing SELinux");
        }
        Ok(android)
    }

    pub(super) fn restore_alexa(&self) -> Result<()> {
        let boot = Path::new("/data/local/echo/bin/boot");
        self.command(
            boot,
            &[Path::new("__boot-launch"), Path::new("restore-alexa")],
            4096,
            restore_deadline(Path::new(ALEXA_JOURNAL)),
            "restore A2 Alexa and Wi-Fi effects",
        )
        .map(drop)
    }

    /// Restarts a running init service: init stops it and starts it again from
    /// its fixed command, so it runs the file that path names now.
    pub(super) fn restart(&mut self, name: &'static str) -> Result<()> {
        self.control("ctl.restart", name, Service::Running)
    }

    /// Sends one init control message and waits for the service to report `state`.
    fn control(&mut self, action: &str, name: &'static str, state: Service) -> Result<()> {
        let _output = self.command(
            Path::new("/system/bin/setprop"),
            &[Path::new(action), Path::new(name)],
            1024,
            DEADLINE,
            "change legacy init service",
        )?;
        let deadline = SystemClock.now().monotonic + DEADLINE;
        while SystemClock.now().monotonic < deadline {
            if self.service(name) == Ok(state) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err("legacy init service did not settle")
    }

    fn property(&self, key: &str) -> Result<String> {
        let value = self.command(
            Path::new("/system/bin/getprop"),
            &[Path::new(key)],
            1024,
            DEADLINE,
            "read Android property",
        )?;
        Ok(value.trim().to_owned())
    }

    fn command(
        &self,
        tool: &Path,
        args: &[&Path],
        limit: u64,
        deadline: Duration,
        failure: &'static str,
    ) -> Result<String> {
        command(&self.runtime, tool, args, limit, deadline, failure)
    }
}

fn command(
    runtime: &Runtime,
    tool: &Path,
    args: &[&Path],
    limit: u64,
    deadline: Duration,
    failure: &'static str,
) -> Result<String> {
    runtime.block_on(async {
        let mut child = Command::new(tool)
            .args(args)
            .env_clear()
            .env("PATH", "/system/bin:/system/xbin:/vendor/bin")
            .env("ANDROID_ROOT", "/system")
            .env("ANDROID_DATA", "/data")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| failure)?;
        let output = child.stdout.take().ok_or(failure)?;
        let mut buffer = String::new();
        let mut reader = output.take(limit + 1);
        let exchange = async {
            reader.read_to_string(&mut buffer).await.map_err(|_| failure)?;
            if buffer.len() as u64 > limit || !child.wait().await.map_err(|_| failure)?.success() {
                return Err(failure);
            }
            Ok(buffer)
        };
        if let Ok(Ok(buffer)) = tokio::time::timeout(deadline, exchange).await {
            Ok(buffer)
        } else {
            let _ = child.kill().await;
            Err(failure)
        }
    })
}

impl Tool for Android {
    fn verify_policy_tool(&self, files: &Files<'_>, path: &Path) -> Result<()> {
        policy::verify_policy_tool(files, path)
    }

    fn policy(&mut self, tool: &Path, args: &[&Path], print: bool) -> Result<String> {
        let cap = if print { 32 * 1024 * 1024 } else { 4096 };
        self.command(tool, args, cap, POLICY_DEADLINE, "apply Echo policy")
    }

    fn policy_owner(&self) -> policy::Owner {
        self.policy
    }
}

impl System for Android {
    fn readonly(&mut self, volume: Volume) -> Result<bool> {
        Ok(volume::mount_state(volume)?.flags.contains(MountFlags::RDONLY))
    }

    fn remount(&mut self, volume: Volume, readonly: bool) -> Result<()> {
        self.marks.remount(&mut Host(&self.runtime), volume, readonly)
    }

    fn service(&mut self, name: &'static str) -> Result<Service> {
        service_state(&self.property(&format!("init.svc.{name}"))?)
    }

    fn set_service(&mut self, name: &'static str, state: Service) -> Result<()> {
        let action = match state {
            Service::Running => "ctl.start",
            Service::Stopped => "ctl.stop",
            Service::Absent => return Err("cannot change missing init service"),
        };
        self.control(action, name, state)
    }

    fn stop_fork_tree(&mut self) -> Result<()> {
        stop_fork_tree().map(drop)
    }

    fn label(&mut self, path: &Path, original: Option<&Path>) -> Result<()> {
        use rustix::fs::CWD;
        let mut buffer = [0; 512];
        let context = if let Some(original) = original {
            let input = files::read_at(CWD, original)?;
            let length = fgetxattr(&input, "security.selinux", &mut buffer[..]).map_err(|_| "read policy context")?;
            &buffer[..length]
        } else {
            b"u:object_r:system_file:s0\0"
        };
        let target = files::read_at(CWD, path)?;
        fsetxattr(&target, "security.selinux", context, XattrFlags::empty()).map_err(|_| "set install file context")?;
        target.sync_all().map_err(|_| "sync install file context")
    }

    fn reboot(&mut self) -> std::result::Result<(), RebootFailure> {
        self.runtime.block_on(async {
            let rejected = RebootFailure::Rejected("submit reboot");
            let mut child = Command::new("/system/bin/reboot")
                .env_clear()
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .map_err(|_| rejected)?;
            match tokio::time::timeout(DEADLINE, child.wait()).await {
                Ok(Ok(status)) if status.success() => Ok(()),
                Ok(Ok(status)) if status.code().is_some() => Err(RebootFailure::Rejected("submit reboot")),
                _ => Err(RebootFailure::Unknown),
            }
        })
    }

    fn step(&mut self, step: Step, restoring: bool) -> Result<()> {
        let status = if restoring { "restored" } else { "completed" };
        let _ = writeln!(std::io::stderr(), "echo-bridge install: {status} {step:?}");
        Ok(())
    }
}

/// The `restore-alexa` budget for the journal at `path`: the base alone when there is none or it is unreadable,
/// which a cut-short restore survives, since it keeps every entry Android has not saved for the next run.
fn restore_deadline(path: &Path) -> Duration {
    use std::io::Read as _;

    let mut bytes = Vec::new();
    let entries = File::open(path)
        .and_then(|file| file.take(ALEXA_JOURNAL_LIMIT).read_to_end(&mut bytes))
        .ok()
        .and_then(|_| echo_boot::alexa::Journal::decode(&bytes).ok())
        .map_or(0, |journal| {
            journal.packages.len() + journal.components.len() + journal.settings.len()
        });
    RESTORE_BASE + RESTORE_PER_ENTRY * u32::try_from(entries).unwrap_or(u32::MAX)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::time::Duration;

    use super::{Service, restore_deadline, service_state};

    #[test]
    fn t3_a2_device_install_restore_budget_grows_with_the_alexa_journal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("alexa.json");
        assert_eq!(restore_deadline(&path), Duration::from_secs(45));
        let journal = br#"{"version":1,"packages":{"com.amazon.bishop":"enabled","com.amazon.paladin":"default"},
            "settings":[{"namespace":"system","key":"smartconn_status","previous":null}]}"#;
        std::fs::write(&path, journal).unwrap();
        assert_eq!(restore_deadline(&path), Duration::from_secs(60));
        std::fs::write(&path, b"not a journal").unwrap();
        assert_eq!(restore_deadline(&path), Duration::from_secs(45));
    }

    #[test]
    fn t3_a2_device_install_counts_restarting_service_as_running() {
        assert_eq!(service_state("running"), Ok(Service::Running));
        assert_eq!(service_state("restarting"), Ok(Service::Running));
        assert_eq!(service_state("stopped"), Ok(Service::Stopped));
        assert_eq!(service_state(""), Ok(Service::Absent));
        assert!(service_state("paused").is_err());
    }
}
