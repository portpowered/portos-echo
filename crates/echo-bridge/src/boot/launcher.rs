use std::{
    ffi::OsString,
    fs::OpenOptions,
    io::Write,
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, ExitCode},
};

use echo_boot::{Identity, Result, Role, Slot, layout};
use echo_bridge::bridge_time::clock_command;
use rustix::{
    process::{self, Gid, Signal, Uid},
    thread::{set_thread_groups, set_thread_res_gid, set_thread_res_uid},
};

const SHELL: &str = "/system/bin/sh";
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
    let mut command = Command::new("/proc/self/exe");
    command
        .env_clear()
        .env("PATH", "/system/bin:/system/xbin:/vendor/bin")
        .env("ANDROID_ROOT", "/system")
        .env("ANDROID_DATA", "/data")
        .args(["__boot-launch", action, &std::process::id().to_string()]);
    command
}

pub(super) fn child(role: Role, slot: Slot) -> Command {
    let mut command = command(role.name());
    command.arg(slot.name());
    command
}

pub(crate) fn launch(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    super::result(run(args))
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

fn run(args: impl IntoIterator<Item = OsString>) -> Result<()> {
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
        [action, parent] if action == "clock" => clock(parent),
        [action, parent] if ["finish", "resume"].contains(&action.as_str()) => {
            drop_identity(Role::Core.identity(), parent)?;
            super::layout_io::acknowledge(action == "finish")
        }
        [action, parent, candidate] => {
            let role = match action.as_str() {
                "device" => Role::Device,
                "core" => Role::Core,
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

fn clock(parent: &str) -> Result<()> {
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
    let args = ["clock".to_owned(), "sync".to_owned()];
    let command = clock_command::parse(&args, false)
        .map_err(|_| "prepare clock sync")?
        .ok_or("prepare clock sync")?;
    command.execute(&mut std::io::stdout()).map_err(|_| "clock sync failed")
}

fn enter(role: Role, slot: Slot, parent: &str) -> Result<()> {
    let (path, _) = super::layout_io::candidate(slot)?;
    process::setsid().map_err(|_| "create role session")?;
    let identity = role.identity();
    drop_identity(identity, parent)?;
    if let Some(domain) = identity.domain {
        OpenOptions::new()
            .write(true)
            .open("/proc/self/attr/exec")
            .and_then(|mut attr| attr.write_all(domain.as_bytes()))
            .map_err(|_| "set device exec context")?;
        let _error = Command::new(SHELL)
            .args(["-c", DEVICE_TRAMPOLINE, "echo-bridge-boot-device"])
            .arg(path)
            .args(["device", "-P", "wyoming", "-D", "-E"])
            .exec();
    } else {
        process::kill_process(process::getpid(), Signal::STOP).map_err(|_| "pause core launch")?;
        let root = Path::new(layout::ROOT);
        let private = root.join(layout::PRIVATE);
        let _error = Command::new(path)
            .env("HOME", root.join(layout::HOME))
            .arg("--config")
            .arg(private.join(layout::CONFIG))
            .arg("--trace")
            .arg(private.join(layout::TRACE))
            .exec();
    }
    Err("execute selected binary")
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
