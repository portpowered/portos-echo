use std::{
    ffi::OsString,
    fs::OpenOptions,
    io::Write,
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, ExitCode},
};

use echo_boot::{Identity, Result, Role, Slot, layout};
use rustix::{
    process::{self, Gid, Signal, Uid},
    thread::{set_thread_groups, set_thread_res_gid, set_thread_res_uid},
};

const SHELL: &str = "/system/bin/sh";
/// The supervisor's process id, for the device role to guard after its last exec.
const SUPERVISOR: &str = "ECHO_BOOT_SUPERVISOR";
// The fixed /system entry is the only exec applying attr/exec. Pause there
// before the candidate can run so the parent can attest the actual domain.
const DEVICE_TRAMPOLINE: &str = r#"
context=
IFS= read -r context </proc/self/attr/current
[ "$context" = u:r:hassmic:s0 ] || exit 1
kill -STOP "$$" || exit 1
exec "$@"
"#;

pub(super) fn require_root() -> Result<()> {
    if cfg!(target_os = "android") && process::getuid().is_root() && process::geteuid().is_root() {
        Ok(())
    } else {
        Err("requires Android root")
    }
}

pub(super) fn command(action: &str) -> Command {
    let mut command = program(Path::new("/proc/self/exe"));
    command.args(["__boot-launch", action, &std::process::id().to_string()]);
    command
}

/// `program` with boot's fixed Android environment and nothing inherited.
pub(super) fn program(program: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", "/system/bin:/system/xbin:/vendor/bin")
        .env("ANDROID_ROOT", "/system")
        .env("ANDROID_DATA", "/data");
    command
}

pub(super) fn child(role: Role, slot: Slot) -> Command {
    let mut command = command(role.name());
    command.arg(slot.name());
    command
}

pub fn launch(args: impl IntoIterator<Item = OsString>, clock_sync: super::ClockSync) -> ExitCode {
    super::result(run(args, clock_sync))
}

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
pub(crate) fn prepare_paired_screen(
    slot: Slot,
    config: &str,
    pairing: &echo_contracts::secret::Secret<String>,
) -> Result<()> {
    let config = echo_config::BridgeConfig::from_toml_str(config).map_err(|_| "invalid screen configuration")?;
    let listen = config.screen.listen;
    let token = pairing.expose().trim();
    if listen.ip() != std::net::Ipv4Addr::LOCALHOST
        || listen.port() == 0
        || config.screen.pairing_token_file != Path::new(layout::ROOT).join("private/screen-pairing.txt")
        || token.is_empty()
        || token.chars().any(char::is_control)
    {
        return Err("invalid installed screen pairing");
    }
    let mut origin = reqwest::Url::parse("http://127.0.0.1").map_err(|_| "build paired screen origin")?;
    origin
        .set_port(Some(listen.port()))
        .map_err(|()| "build paired screen origin")?;
    let token = echo_contracts::secret::Secret::new(token.to_owned());
    let url = echo_screen_server::page_url(origin.as_str(), &token).map_err(|_| "build paired screen URL")?;
    let (_, binary) = super::layout_io::candidate(slot)?;
    let apk = crate::screen_apk::selected(binary)?.ok_or("missing selected screen APK")?;
    super::device_io::DeviceIo::open()?.prepare_paired_screen(apk, &url, super::device_io::log)
}

fn run(args: impl IntoIterator<Item = OsString>, clock_sync: super::ClockSync) -> Result<()> {
    require_root()?;
    let args = args
        .into_iter()
        .map(OsString::into_string)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| "invalid private launch")?;
    match args.as_slice() {
        [action] if action == "restore-alexa" => {
            let _lock = super::layout_io::Layout::open()?;
            super::device_io::DeviceIo::open()?.restore(super::device_io::log)
        }
        [action, parent, candidate] if ["prepare-device", "refresh-screen"].contains(&action.as_str()) => {
            guard_parent(parent)?;
            let device = super::device_io::DeviceIo::open()?;
            let slot = parse_slot(candidate)?;
            let (_, binary) = super::layout_io::candidate(slot)?;
            device.prepare(
                crate::screen_apk::selected(binary),
                action == "prepare-device",
                super::device_io::log,
            )
        }
        [action, parent] if action == "clock" => clock(parent, clock_sync),
        [action, parent] if ["finish", "resume"].contains(&action.as_str()) => {
            drop_identity(Role::Core.identity(), parent)?;
            super::layout_io::acknowledge(action == "finish")
        }
        [action, parent, candidate] => {
            let role = match action.as_str() {
                "device" => Role::Device,
                "core" => Role::Core,
                "exec" => Role::Exec,
                _ => return Err("invalid private role"),
            };
            enter(role, parse_slot(candidate)?, parent)
        }
        _ => Err("invalid private launch"),
    }
}

fn parse_slot(candidate: &str) -> Result<Slot> {
    match candidate {
        layout::CURRENT => Ok(Slot::Current),
        layout::PREVIOUS => Ok(Slot::Previous),
        _ => Err("invalid private slot"),
    }
}

fn clock(parent: &str, clock_sync: super::ClockSync) -> Result<()> {
    drop_identity(
        Identity {
            uid: 0,
            real_gid: 3990,
            effective_gid: 3990,
            groups: &[3990, 3003],
            domain: None,
        },
        parent,
    )?;
    clock_sync()
}

fn enter(role: Role, slot: Slot, parent: &str) -> Result<()> {
    let (path, _) = super::layout_io::candidate(slot)?;
    let root = Path::new(layout::ROOT);
    // Prepared as root: the token and the workspace the dropped uid will own.
    let exec = if role == Role::Exec {
        Some(crate::exec_role::launch::prepare(
            root,
            crate::exec_role::launch::INSTALLED,
        )?)
    } else {
        None
    };
    let identity = role.identity();
    // Also as root: the device role's own state directory, migrated once from the fork's.
    let state = (role == Role::Device).then(|| {
        super::device_state::select(
            root,
            Path::new(super::device_state::FORK),
            (identity.uid, identity.effective_gid),
        )
    });
    process::setsid().map_err(|_| "create role session")?;
    drop_identity(identity, parent)?;
    if let (Some(domain), Some(state)) = (identity.domain, state) {
        OpenOptions::new()
            .write(true)
            .open("/proc/self/attr/exec")
            .and_then(|mut attr| attr.write_all(domain.as_bytes()))
            .map_err(|_| "set device exec context")?;
        let _error = device_command(SHELL, &path, &state, parent).exec();
    } else {
        process::kill_process(process::getpid(), Signal::STOP).map_err(|_| "pause role launch")?;
        let private = root.join(layout::PRIVATE);
        let mut command = Command::new(path);
        if let Some(args) = exec {
            let workspace = root.join(layout::HOME).join("workspace");
            command
                .env("HOME", &workspace)
                .env("TMPDIR", workspace.join(crate::exec_role::TMP))
                .args(args);
        } else {
            command
                .env("HOME", root.join(layout::HOME))
                .arg("--config")
                .arg(private.join(layout::CONFIG))
                .arg("--trace")
                .arg(private.join(layout::TRACE));
        }
        let _error = command.exec();
    }
    Err("execute selected binary")
}

/// The device role's real group (3990, for egress) differs from its effective
/// group. Without `-p` the shell resets the effective group to the real one
/// before the attestation reads it. `state` reaches the satellite as
/// `HASSMIC_STATE`, and the supervisor's pid as `SUPERVISOR`.
fn device_command(shell: &str, path: &Path, state: &Path, parent: &str) -> Command {
    let mut command = Command::new(shell);
    command
        .env("HASSMIC_STATE", state)
        .env(SUPERVISOR, parent)
        .args(["-p", "-c", DEVICE_TRAMPOLINE, "echo-bridge-boot-device"])
        .arg(path)
        .args(["device", "-P", "wyoming", "-D", "-E"]);
    command
}

fn drop_identity(identity: Identity, parent: &str) -> Result<()> {
    // This entry runs immediately after exec of the private launcher, with one thread.
    let groups: Vec<_> = identity.groups.iter().copied().map(Gid::from_raw).collect();
    set_thread_groups(&groups).map_err(|_| "set role supplementary groups")?;
    let effective = Gid::from_raw(identity.effective_gid);
    set_thread_res_gid(Gid::from_raw(identity.real_gid), effective, effective).map_err(|_| "set role gids")?;
    let user = Uid::from_raw(identity.uid);
    set_thread_res_uid(user, user, user).map_err(|_| "set role uid")?;
    guard_parent(parent)
}

/// The device role's exec chain clears the death signal `guard_parent` set:
/// the kernel resets it on the `SELinux` transition into the device domain and
/// on an exec whose real group (3990) is not the effective one (1000). The
/// satellite re-arms it here, after its last exec, so it still dies with the
/// supervisor that started it. Its later switch to the socket group clears it
/// too; `echo-device-sys` sets it again after that switch. Run without boot's
/// variable, it does nothing.
///
/// # Errors
///
/// The variable is not a process id, or that process is no longer the parent.
pub fn guard_device_role() -> Result<()> {
    match std::env::var(SUPERVISOR) {
        Ok(parent) => guard_parent(&parent),
        Err(std::env::VarError::NotPresent) => Ok(()),
        Err(std::env::VarError::NotUnicode(_)) => Err("invalid supervisor process"),
    }
}

/// Every child of the supervisor runs this after its last credential change,
/// which clears the signal: it then dies with the supervisor, abrupt or not.
fn guard_parent(parent: &str) -> Result<()> {
    let expected_parent = parent
        .parse::<i32>()
        .ok()
        .and_then(process::Pid::from_raw)
        .ok_or("invalid supervisor process")?;
    process::set_parent_process_death_signal(Some(Signal::KILL)).map_err(|_| "guard role parent")?;
    if process::getppid() == Some(expected_parent) {
        Ok(())
    } else {
        Err("role supervisor exited")
    }
}

/// T3 device role trampoline: the shell keeps the role's effective group.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::{ffi::OsStr, fs, io::Write as _, os::unix::fs::PermissionsExt, path::Path, process::Command};

    use super::{SUPERVISOR, device_command, guard_device_role};

    const STATUS: &str = "grep ^Gid: /proc/self/status";
    const STAGE: &str = "ECHO_BOOT_TEST_STAGE";
    const STATE: &str = "ECHO_BOOT_TEST_STATE";
    const REPORT: &str = "role-report ";
    const ALIVE: &str = "role-alive";
    const ORPHAN: &str = "boot::launcher::tests::t3_a2_role_neither_holds_the_lock_nor_outlives_its_supervisor";

    /// The test binary plays the supervisor and its device role. The
    /// supervisor takes the lock as `Layout::open` does and starts the role
    /// with boot's variable; the role reports whether it holds the lock, and
    /// holds a lock of its own while it lives. An abrupt supervisor death then
    /// takes the role with it, and the next supervisor takes the lock.
    #[test]
    fn t3_a2_role_neither_holds_the_lock_nor_outlives_its_supervisor() {
        match std::env::var(STAGE).as_deref() {
            Ok("supervisor") => return supervisor_stage().unwrap(),
            Ok("role") => return role_stage().unwrap(),
            _ => (),
        }
        let state = tempfile::tempdir().unwrap();
        let mut supervisor = stage("supervisor", state.path())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let lines = std::io::BufRead::lines(std::io::BufReader::new(supervisor.stdout.take().unwrap()));
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || lines.map_while(Result::ok).try_for_each(|line| sender.send(line)));
        let bound = std::time::Duration::from_secs(60);
        let role = std::iter::from_fn(|| receiver.recv_timeout(bound).ok())
            .find_map(|line| line.strip_prefix(REPORT).map(str::to_owned));
        supervisor.kill().unwrap();
        supervisor.wait().unwrap();
        let (pid, lock) = role
            .as_deref()
            .and_then(|role| role.split_once(' '))
            .expect("role report");

        // The role's own lock is free once the role has exited.
        let (sender, receiver) = std::sync::mpsc::channel();
        let alive = fs::File::open(state.path().join(ALIVE)).unwrap();
        std::thread::spawn(move || sender.send(alive.lock().is_ok()));
        let exited = receiver.recv_timeout(bound);
        if exited.is_err() {
            let pid = rustix::process::Pid::from_raw(pid.parse().unwrap()).unwrap();
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        }

        assert_eq!(lock, "lock=absent");
        assert_eq!(exited, Ok(true), "role {pid} outlived its supervisor");
        assert!(super::super::layout_io::supervisor_lock(state.path()).is_ok());
    }

    /// A stage runs until it is killed; it returns only on failure.
    type Stage = Result<(), Box<dyn std::error::Error>>;

    fn stage(name: &str, state: &Path) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap_or_default());
        command
            .args(["--exact", ORPHAN, "--nocapture", "--test-threads=1"])
            .env(STAGE, name)
            .env(STATE, state)
            .stderr(std::process::Stdio::null());
        command
    }

    /// Holds the lock and keeps the thread that started the role waiting on
    /// it: the death signal follows the thread that forked the child.
    fn supervisor_stage() -> Stage {
        let state = std::path::PathBuf::from(std::env::var_os(STATE).ok_or("state")?);
        let _lock = super::super::layout_io::supervisor_lock(&state)?;
        let mut role = stage("role", &state)
            .env(SUPERVISOR, std::process::id().to_string())
            .spawn()?;
        role.wait()?;
        Err("role exited".into())
    }

    fn role_stage() -> Stage {
        guard_device_role()?;
        let state = std::path::PathBuf::from(std::env::var_os(STATE).ok_or("state")?);
        let alive = fs::File::create(state.join(ALIVE))?;
        alive.lock()?;
        let lock = fs::canonicalize(state.join("supervisor.lock"))?;
        let held = fs::read_dir("/proc/self/fd")?
            .filter_map(|fd| fs::read_link(fd.ok()?.path()).ok())
            .any(|target| target == lock);
        let lock = if held { "held" } else { "absent" };
        // libtest has begun a line: start a fresh one.
        writeln!(std::io::stdout(), "\n{REPORT}{} lock={lock}", std::process::id())?;
        loop {
            std::thread::park();
        }
    }

    #[test]
    fn t3_a2_device_trampoline_runs_privileged_shell() {
        let state = Path::new("/data/local/echo/device-state");
        let command = device_command("/system/bin/sh", Path::new("/data/local/echo/bin/current"), state, "41");
        let args: Vec<_> = command.get_args().map(|arg| arg.to_str().unwrap()).collect();

        assert_eq!(command.get_program(), OsStr::new("/system/bin/sh"));
        let envs: Vec<_> = command.get_envs().collect();
        assert_eq!(
            envs,
            [
                (OsStr::new(SUPERVISOR), Some(OsStr::new("41"))),
                (OsStr::new("HASSMIC_STATE"), Some(state.as_os_str()))
            ]
        );
        assert_eq!(args[..2], ["-p", "-c"]);
        assert!(args[2].contains("exec \"$@\""));
        assert_eq!(
            args[3..],
            [
                "echo-bridge-boot-device",
                "/data/local/echo/bin/current",
                "device",
                "-P",
                "wyoming",
                "-D",
                "-E"
            ]
        );
    }

    /// A setgid launcher gives the shell a real group that differs from its
    /// effective group, as the device role's 3990/1000 split does on the Echo.
    #[test]
    fn t3_a2_device_trampoline_keeps_effective_group() {
        let Some(group) = supplementary_group() else {
            assert!(
                std::env::var_os("CI").is_none(),
                "CI runner needs a supplementary group"
            );
            writeln!(
                std::io::stdout(),
                "skipped: no supplementary group distinct from the primary group"
            )
            .unwrap();
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let launcher = dir.path().join("env");
        fs::copy("/usr/bin/env", &launcher).unwrap();
        rustix::fs::chown(&launcher, None, Some(rustix::process::Gid::from_raw(group))).unwrap();
        fs::set_permissions(&launcher, fs::Permissions::from_mode(0o2755)).unwrap();
        let real = rustix::process::getgid().as_raw();
        let direct = gids(Command::new(&launcher).args(["sh", "-p", "-c", STATUS])).unwrap();
        if direct[1] != group {
            assert!(std::env::var_os("CI").is_none(), "setgid launcher had no effect");
            writeln!(
                std::io::stdout(),
                "skipped: setgid has no effect on {}",
                dir.path().display()
            )
            .unwrap();
            return;
        }

        let device = device_command("/bin/sh", Path::new("/unused"), Path::new("/unused"), "1");
        let flags: Vec<_> = device.get_args().take_while(|arg| *arg != "-c").collect();
        let privileged = gids(Command::new(&launcher).arg("/bin/sh").args(&flags).args(["-c", STATUS])).unwrap();
        let plain = gids(Command::new(&launcher).args(["/bin/sh", "-c", STATUS])).unwrap();

        assert_eq!(flags, ["-p"]);
        assert_eq!(privileged, [real, group, group, group]);
        assert_eq!(
            plain[1], real,
            "fixture shell must reset the effective group without -p"
        );
        writeln!(std::io::stdout(), "privileged={privileged:?} plain={plain:?}").unwrap();
    }

    fn supplementary_group() -> Option<u32> {
        let primary = rustix::process::getgid().as_raw();
        rustix::process::getgroups()
            .ok()?
            .into_iter()
            .map(rustix::process::Gid::as_raw)
            .find(|group| *group != primary)
    }

    fn gids(command: &mut Command) -> Result<Vec<u32>, Box<dyn std::error::Error>> {
        let output = command.output()?;
        assert!(output.status.success(), "{output:?}");
        let gids = String::from_utf8(output.stdout)?
            .split_ascii_whitespace()
            .skip(1)
            .map(str::parse)
            .collect::<Result<_, _>>()?;
        Ok(gids)
    }
}
