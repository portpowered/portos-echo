//! Private Android transport for the native installer. Each fixed operation
//! requires a verified active receipt and takes the installer directory lock.
use std::{
    ffi::OsString,
    fs::File,
    io::{Read, Write},
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

use echo_boot::{Result, Role, layout};
use echo_contracts::secret::Secret;
use echo_core_api::{Clock, SystemClock};
use rustix::{
    fs::{self as unix, Mode, OFlags},
    process::{self, Gid, Uid},
    thread::{set_thread_groups, set_thread_res_gid, set_thread_res_uid},
};

use super::{
    Action, android,
    files::{self, Files},
    payload, transaction,
    transaction::lifecycle::{Lifecycle, SUPERVISOR_SERVICE},
};

#[path = "host/egress.rs"]
pub(super) mod egress;
#[path = "host/observations.rs"]
pub(super) mod observations;
#[path = "host/private.rs"]
mod private;
#[path = "host/recarry.rs"]
pub(super) mod recarry;
mod reclaim;
#[path = "host/stage.rs"]
pub(super) mod stage;

const ROOT: &str = layout::ROOT;
const BOOT: &str = "/data/local/echo/bin/boot";
const CONFIG: &str = "/data/local/echo/private/bridge.toml";
/// A sign-in child must outlive the code it shows: the `ChatGPT` device code
/// lasts 15 minutes (the Codex app server's device flow). Stopping it sooner
/// leaves the user with a dead code.
const SIGNIN_LIMIT: Duration = Duration::from_mins(20);
/// The Port OS link code lives for the server's `expires_in` (1800 s in the
/// `echo-mcp-auth` fixtures).
const LINK_LIMIT: Duration = Duration::from_mins(35);
const STATUS_LIMIT: Duration = Duration::from_secs(20);
/// A child that outlives its limit is killed and reported with this error.
const CHILD_TIMED_OUT: &str = "private installer process timed out";

pub(super) fn dispatch(child: bool, args: &[OsString]) -> Result<()> {
    if !(cfg!(target_os = "android") && process::getuid().is_root() && process::geteuid().is_root()) {
        return Err("requires Android root");
    }
    let args = args
        .iter()
        .map(|arg| arg.to_str().ok_or("invalid installer operation"))
        .collect::<Result<Vec<_>>>()?;
    if child {
        return run_child(&args);
    }
    let files = Files {
        root: Path::new("/"),
        root_uid: 0,
        set_owner: android::set_owner,
    };
    if let ["--receive-stage", path] = args.as_slice() {
        stage::receive(&files, path, std::io::stdin().lock())?;
        return output("release staged");
    }
    let action = match args.as_slice() {
        ["update", stage] if super::absolute_path(stage) => Some(Action::Update(stage)),
        ["rollback"] => Some(Action::Rollback),
        ["uninstall"] => Some(Action::Uninstall { purge: false }),
        ["uninstall", "--purge"] => Some(Action::Uninstall { purge: true }),
        ["finish-retirement"] => Some(Action::FinishRetirement),
        _ => None,
    };
    if let Some(action) = action {
        return output(&transaction::lifecycle::run(
            &files,
            &mut android::Android::open(android::model::Boards::AndUntested)?,
            action,
        )?);
    }
    if args == ["reclaim-caches"] {
        return reclaim_active(&files, private::park, private::private, output);
    }
    let lock = files.protected(&files.path("/data/local"))?;
    lock.try_lock_shared().map_err(|_| "installer already running")?;
    let receipt = transaction::active_receipt(&files)?;
    run(&files, &receipt, &args)
}

pub(super) fn reclaim_active(
    files: &Files<'_>,
    park: impl FnOnce(&Files<'_>) -> Result<()>,
    open_private: impl FnOnce(&Files<'_>) -> Result<File>,
    emit: impl FnOnce(&str) -> Result<()>,
) -> Result<()> {
    let lock = files.protected(&files.path("/data/local"))?;
    lock.try_lock_shared().map_err(|_| "installer already running")?;
    transaction::active_receipt(files)?;
    let _account = account_lock(files)?;
    let root = open_private(files)?;
    if park(files).is_err() {
        emit("stop_failed")?;
        return Err("bridge did not stop");
    }
    reclaim::remove(
        &root,
        unix::fstat(&lock).map_err(|_| "inspect data directory")?.st_dev,
        emit,
    )
}

impl Lifecycle for android::Android {
    fn installed_screen_signer(&self, _files: &Files<'_>) -> Result<Option<[u8; 32]>> {
        #[cfg(target_os = "android")]
        {
            crate::boot::installed_screen_signer()
        }
        #[cfg(not(target_os = "android"))]
        Err("requires Android root")
    }

    fn park(&mut self, files: &Files<'_>) -> Result<()> {
        // With no supervisor to acknowledge, park on its behalf under its lock.
        if let Some(lock) = transaction::repair::supervisor_down(files)? {
            private::park_down(files)?;
            self.supervisor = Some(lock);
            return Ok(());
        }
        private::park_fresh(files)
    }

    fn verify_onboarding_park(&mut self, files: &Files<'_>) -> Result<()> {
        private::parked(files)
    }

    fn resume(&mut self, files: &Files<'_>) -> Result<()> {
        let resumed = private::resume(files);
        self.supervisor = None;
        resumed
    }

    fn restore_boot_effects(&mut self, _files: &Files<'_>) -> Result<()> {
        self.restore_alexa()
    }

    fn restart_service(&mut self, name: &'static str) -> Result<()> {
        // Holding the boot lock keeps init's supervisor out until resume.
        if self.supervisor.is_some() && name == SUPERVISOR_SERVICE {
            return Ok(());
        }
        self.restart(name)
    }
}

pub(super) fn run(files: &Files<'_>, receipt: &transaction::Receipt, args: &[&str]) -> Result<()> {
    match args {
        ["owner"] => output(receipt.current_release.as_deref().ok_or("missing active release")?),
        [operation @ ("startup" | "status")] => output(&observations::status(files, receipt, *operation == "status")?),
        ["doctor"] => output(&observations::doctor(files)?),
        ["setup-config"] => private_read(files, layout::CONFIG, 1024 * 1024),
        ["setup-pairing"] => private_read(files, payload::PAIRING, 16_384),
        ["prepare-screen"] => {
            let _account = account_lock(files)?;
            private::parked(files)?;
            let slot = transaction::selected_slot(files)?;
            let config = files::read_text(private::read(files, layout::CONFIG)?, 1024 * 1024)?;
            let pairing = files::read_text(private::read(files, payload::PAIRING)?, 16_384)?;
            crate::boot::prepare_paired_screen(slot, &config, &Secret::new(pairing))?;
            output("screen ready")
        }
        ["confirm-cursor"] => output(&observations::cursor(files)?),
        ["confirm-check", cursor] => output(observations::confirm(files, cursor)?),
        ["stop"] => {
            let _account = account_lock(files)?;
            private::park(files)?;
            output("echo-install: stopped")
        }
        // Carry only: never checks status or signs in, so it cannot prompt.
        ["recarry"] => {
            let _account = account_lock(files)?;
            private::parked(files)?;
            let carried = recarry::run(files, receipt, &private::private(files)?, android::stop_fork_tree)?;
            output(&format!("echo-install: recarried {carried}"))
        }
        ["request-park"] => {
            let _account = account_lock(files)?;
            private::request_park(files)
        }
        ["start"] => {
            let _account = account_lock(files)?;
            private::resume(files)
        }
        ["config-write"] => {
            let _account = account_lock(files)?;
            let bytes = read_input(1024 * 1024)?;
            let config = std::str::from_utf8(bytes.expose()).map_err(|_| "invalid setup config")?;
            private::replace(files, layout::CONFIG, payload::migrate_config(config)?.as_bytes())
        }
        ["api-key-write", leaf] => {
            let _account = account_lock(files)?;
            private::replace_key(files, leaf, read_input(16_384)?.expose())
        }
        [operation @ ("signin" | "ensure-signin" | "api-key-status" | "link")] => account(files, receipt, operation),
        _ => Err("invalid installer operation"),
    }
}

fn private_read(files: &Files<'_>, leaf: &str, limit: u64) -> Result<()> {
    let value = files::read_text(private::read(files, leaf)?, limit)?;
    write!(std::io::stdout(), "{value}").map_err(|_| "write private projection")
}

fn read_input(limit: u64) -> Result<Secret<Vec<u8>>> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .lock()
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "read private input")?;
    if bytes.is_empty() || bytes.len() as u64 > limit {
        return Err("invalid private input size");
    }
    Ok(Secret::new(bytes))
}

fn output(line: &str) -> Result<()> {
    writeln!(std::io::stdout(), "{line}").map_err(|_| "write install result")
}

fn account_lock(files: &Files<'_>) -> Result<File> {
    let work = files.path("/data/local/echo/bin/.install");
    let lock = lock_account_file(files, &work, OFlags::CREATE)?;
    // Hold through any child cleanup. An interrupted adb process cannot let
    // another account owner enter while a child still has the lock.
    rustix::io::fcntl_setfd(&lock, rustix::io::FdFlags::empty()).map_err(|_| "inherit account lock")?;
    Ok(lock)
}

pub(super) fn lock_existing_account(files: &Files<'_>, work: &Path) -> Result<Option<File>> {
    // The caller holds the exclusive installer lock. A missing file means no
    // account operation can have opened it, and no new owner can enter.
    if files::exists(&work.join("account.lock"))? {
        return lock_account_file(files, work, OFlags::empty()).map(Some);
    }
    Ok(None)
}

fn lock_account_file(files: &Files<'_>, work: &Path, flags: OFlags) -> Result<File> {
    let dir = files.protected(work)?;
    let lock = unix::openat(
        &dir,
        "account.lock",
        flags | OFlags::RDWR | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .map(File::from)
    .map_err(|_| "open account lock")?;
    lock.try_lock().map_err(|_| "account operation still active")?;
    Ok(lock)
}

fn account(files: &Files<'_>, receipt: &transaction::Receipt, operation: &str) -> Result<()> {
    let _account = account_lock(files)?;
    let _config = private::read(files, layout::CONFIG)?;
    if operation == "link" {
        if !observations::core_running(files)? {
            return Err("running A2 core required");
        }
    } else {
        private::parked(files)?;
    }
    match operation {
        "ensure-signin" => recarry::ensure_signin(
            || recarry::run(files, receipt, &private::private(files)?, android::stop_fork_tree),
            |child| child_succeeded(child, if child == "status" { STATUS_LIMIT } else { SIGNIN_LIMIT }),
        )?,
        "api-key-status" if child_succeeded("api-key-status", STATUS_LIMIT)? => (),
        "api-key-status" => return Err("bridge did not report API-key mode"),
        _ => require_child(operation)?,
    }
    output(&format!("echo-install: {operation} completed"))
}

fn require_child(operation: &str) -> Result<()> {
    let limit = if operation == "link" { LINK_LIMIT } else { SIGNIN_LIMIT };
    if child_succeeded(operation, limit)? {
        Ok(())
    } else {
        Err("account operation failed")
    }
}

fn child_succeeded(operation: &str, limit: Duration) -> Result<bool> {
    let mut child = Command::new(BOOT)
        .args(["install", "--host-child", operation])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "start private installer process")?;
    let deadline = SystemClock.now().monotonic + limit;
    loop {
        if let Some(status) = child.try_wait().map_err(|_| "observe private installer process")? {
            return Ok(status.success());
        }
        if SystemClock.now().monotonic >= deadline {
            let leader = i32::try_from(child.id())
                .ok()
                .and_then(process::Pid::from_raw)
                .ok_or("invalid process group")?;
            process::kill_process_group(leader, process::Signal::KILL).map_err(|_| "stop private installer process")?;
            child.wait().map_err(|_| "reap private installer process")?;
            return Err(CHILD_TIMED_OUT);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// An account child dies with its host operation. adb ends that operation
/// when its session closes (Ctrl+C on the host), and a sign-in left behind
/// would keep the inherited account lock and the parked supervisor's
/// account owner. A credential change clears the death signal, so it is set
/// after the identity drop, and a parent already gone refuses to start.
fn guard_parent(parent: Option<process::Pid>) -> Result<()> {
    process::set_parent_process_death_signal(Some(process::Signal::KILL)).map_err(|_| "guard account parent")?;
    if parent.is_some() && process::getppid() == parent {
        Ok(())
    } else {
        Err("account operation orphaned")
    }
}

fn run_child(args: &[&str]) -> Result<()> {
    let [operation @ ("status" | "signin" | "link" | "api-key-status" | "egress")] = args else {
        return Err("invalid account operation");
    };
    let parent = process::getppid().filter(|pid| *pid != process::Pid::INIT);
    let identity = Role::Core.identity();
    let groups: Vec<_> = identity.groups.iter().copied().map(Gid::from_raw).collect();
    set_thread_groups(&groups).map_err(|_| "set installer groups")?;
    let gid = Gid::from_raw(identity.effective_gid);
    set_thread_res_gid(Gid::from_raw(identity.real_gid), gid, gid).map_err(|_| "set installer gid")?;
    let uid = Uid::from_raw(identity.uid);
    set_thread_res_uid(uid, uid, uid).map_err(|_| "set installer uid")?;
    guard_parent(parent)?;
    let command = |program: &str| {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("HOME", Path::new(ROOT).join(layout::HOME))
            .env("PATH", "/system/bin:/system/xbin:/vendor/bin")
            .env("ANDROID_ROOT", "/system")
            .env("ANDROID_DATA", "/data");
        command
    };
    if *operation == "egress" {
        return if egress::reachable("chatgpt.com", 443, Duration::from_secs(5)) {
            Ok(())
        } else {
            Err("A2 egress probe failed")
        };
    }
    let mut bridge = command("/data/local/echo/bin/current");
    let verb = if *operation == "api-key-status" {
        "status"
    } else {
        operation
    };
    bridge.args([verb, "--config", CONFIG]);
    if *operation == "api-key-status" {
        let result = bridge.output().map_err(|_| "inspect API-key mode")?;
        return if result.status.success()
            && result
                .stdout
                .split(|byte| *byte == b'\n')
                .any(|line| line == b"mode: api-key")
        {
            Ok(())
        } else {
            Err("bridge did not report API-key mode")
        };
    }
    let _error = bridge.exec();
    Err("execute A2 account operation")
}

#[cfg(test)]
mod tests {
    use rustix::process;

    #[test]
    fn account_child_refuses_to_outlive_its_host_operation() {
        assert_eq!(super::guard_parent(None), Err("account operation orphaned"));
        let elsewhere = process::Pid::from_raw(i32::MAX);
        assert_eq!(super::guard_parent(elsewhere), Err("account operation orphaned"));
        assert_eq!(super::guard_parent(process::getppid()), Ok(()));
        assert_eq!(process::parent_process_death_signal(), Ok(Some(process::Signal::KILL)));
        assert_eq!(process::set_parent_process_death_signal(None), Ok(()));
    }
}
