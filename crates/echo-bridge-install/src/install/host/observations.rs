use std::{
    fmt::Write as _,
    fs::{self, File, Metadata},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
    time::{Duration, UNIX_EPOCH},
};

use echo_boot::{Result, Role, Slot, layout};
use echo_core_api::{Clock, SystemClock};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::super::{
    files::{self, Files},
    transaction::{Receipt, lifecycle},
};
use super::{CHILD_TIMED_OUT, CONFIG, child_succeeded, private};

const TRACE_LIMIT: u64 = 64 * 1024 * 1024;
const READY: &str = "wake=confirmed\nlink=connected\nrun=started";
const PENDING: &str = "wake=pending\nlink=pending\nrun=pending";
/// The egress child starts a second `bin/boot` and resolves a name before its
/// 5 s connect; on a loaded Echo Show 5 that start alone can take seconds.
const EGRESS_LIMIT: Duration = Duration::from_secs(15);

pub(super) fn status(files: &Files<'_>, receipt: &Receipt, require_stable: bool) -> Result<String> {
    let roles = roles(files)?;
    let stable = if require_stable { ready_slot(files)? } else { None };
    let (process, user, slot) = running_status(roles.core, require_stable, stable);
    let link = match (user, roles.satellite()) {
        ("nobody", true) if fs::read_to_string("/proc/net/unix").is_ok_and(|table| satellite_connected(&table)) => {
            "client connected"
        }
        (_, true) => "unavailable",
        (_, false) => "no Home Assistant link",
    };
    let (current, previous) = receipt.versions(slot);
    let current = current.unwrap_or("null");
    let previous = previous.unwrap_or("null");
    Ok(format!(
        "process={process}\nprocess_user={user}\nuptime_seconds=unavailable\nhassmic_link={link}\nversion_current={current}\nversion_previous={previous}"
    ))
}

fn running_status(
    core: Option<(Slot, bool)>,
    require_stable: bool,
    stable: Option<Slot>,
) -> (&'static str, &'static str, Slot) {
    match core {
        Some((slot, true)) if !require_stable || stable == Some(slot) => ("running", "nobody", slot),
        Some((_, false)) => ("running", "unavailable", Slot::Current),
        _ => ("stopped", "unavailable", Slot::Current),
    }
}

fn ready_slot(files: &Files<'_>) -> Result<Option<Slot>> {
    let digest = files::read_text(
        files.trusted_file(&files.path("/data/local/echo/bin/.install/current.sha256"))?,
        64,
    )?;
    Ok(lifecycle::selection(files, &digest)?.and_then(|(slot, stable)| stable.then_some(slot)))
}

fn satellite_connected(table: &str) -> bool {
    table.lines().any(|line| {
        let mut fields = line.split_ascii_whitespace();
        fields.nth(4) == Some("0001")
            && fields.next() == Some("03")
            && fields.nth(1) == Some(echo_device::WYOMING_SOCKET)
    })
}

pub(super) fn core_running(files: &Files<'_>) -> Result<bool> {
    match roles(files)?.core {
        Some((_, false)) => Err("unsafe running A2 core"),
        value => Ok(value.is_some()),
    }
}

pub(super) fn children_running(files: &Files<'_>) -> Result<bool> {
    let roles = roles(files)?;
    Ok(roles.core.is_some() || roles.device)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(in crate::install) struct Running {
    pub(in crate::install) core: Option<(Slot, bool)>,
    pub(in crate::install) device: bool,
    pub(in crate::install) verified_device: bool,
}

impl Running {
    fn satellite(&self) -> bool {
        self.verified_device
            && fs::symlink_metadata(echo_device::WYOMING_SOCKET).is_ok_and(|file| file.file_type().is_socket())
    }

    fn nobody(&self) -> bool {
        self.core.is_some_and(|(_, verified)| verified)
    }
}

/// A process running a release image in the device role.
struct Seen {
    pid: u32,
    parent: u32,
    group: u32,
    allowed: bool,
}

fn roles(files: &Files<'_>) -> Result<Running> {
    roles_in(files, Path::new("/proc"))
}

/// The device role is counted by its process group leader. hassmic forks
/// helpers into the leader's group; the supervisor, a child subreaper, adopts
/// them when their parent exits. Such a helper is part of the one device role.
/// A second leader, or any other process with the role, fails verification.
pub(in crate::install) fn roles_in(files: &Files<'_>, proc: &Path) -> Result<Running> {
    let current = slot_image(files, Slot::Current)?;
    let previous = slot_image(files, Slot::Previous)?;
    let mut running = Running::default();
    let mut devices = Vec::new();
    for entry in fs::read_dir(proc).map_err(|_| "read A2 processes")? {
        let Ok(entry) = entry else { continue };
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else {
            continue;
        };
        let path = entry.path();
        let Ok(exe) = fs::metadata(path.join("exe")) else {
            continue;
        };
        let image = Some(identity(&exe));
        let slot = if image == current {
            Slot::Current
        } else if image == previous {
            Slot::Previous
        } else {
            continue;
        };
        match role(&path) {
            Some((Role::Core, allowed)) => running.core = Some((slot, running.core.is_none() && allowed)),
            Some((Role::Device, allowed)) => {
                // A process whose ids cannot be read counts as an unverified device.
                let (parent, group) = parent_and_group(&path).unwrap_or((0, 0));
                devices.push(Seen {
                    pid,
                    parent,
                    group,
                    allowed,
                });
            }
            _ => (),
        }
    }
    running.device = !devices.is_empty();
    running.verified_device = verified_device(&devices);
    Ok(running)
}

fn verified_device(devices: &[Seen]) -> bool {
    let mut leaders = devices.iter().filter(|seen| seen.pid == seen.group);
    let (Some(leader), None) = (leaders.next(), leaders.next()) else {
        return false;
    };
    devices.iter().all(|seen| {
        seen.allowed
            && (seen.pid == leader.pid
                || (seen.group == leader.group && (seen.parent == leader.pid || seen.parent == leader.parent)))
    })
}

/// The parent and process group from `/proc/<pid>/stat`.
fn parent_and_group(path: &Path) -> Option<(u32, u32)> {
    let stat = fs::read_to_string(path.join("stat")).ok()?;
    let mut fields = stat.rsplit_once(") ")?.1.split_ascii_whitespace().skip(1);
    Some((fields.next()?.parse().ok()?, fields.next()?.parse().ok()?))
}

fn slot_image(files: &Files<'_>, slot: Slot) -> Result<Option<(u64, u64)>> {
    let path = files.path(layout::ROOT).join(layout::BIN).join(slot.name());
    if !files::exists(&path)? {
        return Ok(None);
    }
    let meta = files
        .trusted_file(&path)?
        .metadata()
        .map_err(|_| "inspect selected image")?;
    Ok(Some(identity(&meta)))
}

fn role(path: &Path) -> Option<(Role, bool)> {
    let argv = fs::read(path.join("cmdline")).ok()?;
    let fields: Vec<_> = argv.strip_suffix(&[0])?.split(|byte| *byte == 0).collect();
    let role = match fields.as_slice() {
        [
            _,
            b"--config",
            config,
            b"--trace",
            b"/data/local/echo/private/bridge.trace",
        ] if *config == CONFIG.as_bytes() => Role::Core,
        [_, b"device", b"-P", b"wyoming", b"-D", b"-E"] => Role::Device,
        _ => return None,
    };
    let status = fs::read_to_string(path.join("status")).ok()?;
    let identity = role.identity();
    let ids = |name: &str| -> Option<Vec<u32>> {
        status
            .lines()
            .find_map(|line| line.strip_prefix(name))?
            .split_ascii_whitespace()
            .map(|value| value.parse().ok())
            .collect()
    };
    let gids = [
        identity.real_gid,
        identity.effective_gid,
        identity.effective_gid,
        identity.effective_gid,
    ];
    let mut groups = identity.groups.to_vec();
    groups.sort_unstable();
    let correct = ids("Uid:").as_deref() == Some(&[identity.uid; 4])
        && ids("Gid:").as_deref() == Some(&gids)
        && ids("Groups:").as_deref() == Some(&groups)
        && identity.domain.is_none_or(|expected| {
            fs::read_to_string(path.join("attr/current"))
                .is_ok_and(|context| context.trim_end_matches(['\0', '\n']) == expected)
        });
    Some((role, correct))
}

pub(super) fn doctor(files: &Files<'_>) -> Result<String> {
    let roles = roles(files)?;
    let status = |passed| if passed { "ok" } else { "failed" };
    let epoch = SystemClock
        .now()
        .wall
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "read Echo clock")?
        .as_secs();
    let free = rustix::fs::statvfs(layout::ROOT).map_err(|_| "read Echo disk")?;
    let space = free.f_bavail.saturating_mul(free.f_frsize) / 1024;
    // A probe out of time is its own verdict, not a failed doctor.
    let egress = match child_succeeded("egress", EGRESS_LIMIT) {
        Ok(passed) => status(passed),
        Err(CHILD_TIMED_OUT) => "timeout",
        Err(error) => return Err(error),
    };
    let user = if roles.nobody() { "nobody" } else { "unavailable" };
    Ok(format!(
        "hassmic={}\negress={egress}\nclock={epoch}\ndisk_free={space}\nprocess_user={user}",
        status(roles.satellite()),
    ))
}

pub(super) fn cursor(files: &Files<'_>) -> Result<String> {
    let mut source = private::read(files, layout::TRACE)?;
    let meta = source.metadata().map_err(|_| "inspect wake trace")?;
    let (device, inode) = identity(&meta);
    let length = meta.len();
    let digest = prefix(&mut source, length)?;
    Ok(format!("{device}:{inode}:{length}:{digest}"))
}

pub(super) fn confirm(files: &Files<'_>, cursor: &str) -> Result<&'static str> {
    let mut parts = cursor.split(':');
    let number = |part: Option<&str>| {
        part.and_then(|part| part.parse::<u64>().ok())
            .ok_or("invalid wake cursor")
    };
    let wanted = (number(parts.next())?, number(parts.next())?);
    let length = number(parts.next())?;
    let digest = parts.next().ok_or("invalid wake cursor")?;
    if parts.next().is_some() {
        return Err("invalid wake cursor");
    }
    let mut trace = private::read(files, layout::TRACE)?;
    let meta = trace.metadata().map_err(|_| "inspect wake trace")?;
    if identity(&meta) != wanted || prefix(&mut trace, length)? != digest {
        return Err("wake trace changed");
    }
    let candidate = run_evidence(trace.try_clone().map_err(|_| "read wake trace")?)?;
    if prefix(&mut trace, length)? != digest
        || private::read(files, layout::TRACE)?
            .metadata()
            .map_or(true, |meta| identity(&meta) != wanted)
    {
        return Err("wake trace changed");
    }
    let roles = roles(files)?;
    Ok(if candidate && roles.nobody() && roles.satellite() {
        READY
    } else {
        PENDING
    })
}

fn identity(meta: &Metadata) -> (u64, u64) {
    (meta.dev(), meta.ino())
}

fn prefix(source: &mut File, length: u64) -> Result<String> {
    if length > TRACE_LIMIT {
        return Err("wake trace too large");
    }
    source.seek(SeekFrom::Start(0)).map_err(|_| "read wake trace")?;
    let mut hasher = Sha256::new();
    let mut reader = BufReader::new(source.take(length));
    let mut last = None;
    loop {
        let bytes = reader.fill_buf().map_err(|_| "read wake trace")?;
        if bytes.is_empty() {
            break;
        }
        last = bytes.last().copied();
        hasher.update(bytes);
        let count = bytes.len();
        reader.consume(count);
    }
    if reader.into_inner().limit() != 0 || (length != 0 && last != Some(b'\n')) {
        return Err("incomplete wake trace");
    }
    let mut digest = String::with_capacity(64);
    for byte in hasher.finalize() {
        write!(digest, "{byte:02x}").map_err(|_| "encode wake digest")?;
    }
    Ok(digest)
}

#[derive(Deserialize)]
struct TraceFrame<'a> {
    event: &'a str,
    run_id: Option<&'a str>,
    provider_auth_mode: Option<&'a str>,
}

impl TraceFrame<'_> {
    fn sequence(&self) -> Option<u64> {
        self.run_id?
            .strip_prefix("run-")?
            .parse::<u64>()
            .ok()
            .filter(|id| *id != 0)
    }
}

fn run_evidence(trace: impl Read) -> Result<bool> {
    let mut reader = BufReader::new(trace.take(1024 * 1024));
    let mut frame = Vec::new();
    let mut observing = None;
    let mut found = false;
    while reader.read_until(b'\n', &mut frame).map_err(|_| "read wake trace")? != 0 {
        if !frame.ends_with(b"\n") {
            return Ok(false);
        }
        if let Ok(run) = serde_json::from_slice::<TraceFrame<'_>>(&frame)
            && let Some(id) = run.sequence()
            && matches!(run.provider_auth_mode, Some("chatgpt" | "api_key"))
        {
            match run.event {
                "wyoming.run_started" => observing = Some(id),
                "run.started" => (),
                // This event follows both run-start frames for endpoint sessions.
                "endpoint.session_started" if observing == Some(id) => observing = None,
                _ if observing == Some(id) => found = true,
                _ => (),
            }
        }
        frame.clear();
    }
    Ok(found && reader.into_inner().limit() != 0)
}

#[cfg(test)]
mod tests {
    use super::{Slot, run_evidence, running_status, satellite_connected};
    use std::fmt::Write as _;

    #[test]
    fn a2_startup_reports_verified_process_before_stability() {
        let current = Some((Slot::Current, true));
        assert_eq!(
            running_status(current, false, None),
            ("running", "nobody", Slot::Current)
        );
        assert_eq!(
            running_status(current, true, None),
            ("stopped", "unavailable", Slot::Current)
        );
        assert_eq!(
            running_status(current, true, Some(Slot::Previous)),
            ("stopped", "unavailable", Slot::Current)
        );
        assert_eq!(
            running_status(current, true, Some(Slot::Current)),
            ("running", "nobody", Slot::Current)
        );
        assert_eq!(
            running_status(Some((Slot::Current, false)), false, None),
            ("running", "unavailable", Slot::Current)
        );
        assert_eq!(
            running_status(Some((Slot::Previous, true)), false, None),
            ("running", "nobody", Slot::Previous)
        );
    }

    #[test]
    fn a2_wake_requires_a_complete_local_run_and_rejects_remote_or_stale_runs() {
        let mut trace = String::new();
        let record = |trace: &mut String, event: &str, id: u8| {
            writeln!(
                trace,
                r#"{{"event":"{event}","run_id":"run-{id}","provider_auth_mode":"chatgpt"}}"#
            )
            .unwrap();
        };
        record(&mut trace, "wyoming.run_started", 1);
        record(&mut trace, "run.started", 1);
        assert_eq!(run_evidence(trace.as_bytes()), Ok(false));
        record(&mut trace, "endpoint.session_started", 1);
        record(&mut trace, "mic.completed", 1);
        assert_eq!(run_evidence(trace.as_bytes()), Ok(false));
        let baseline = trace.len();
        record(&mut trace, "mic.completed", 2);
        assert_eq!(run_evidence(&trace.as_bytes()[baseline..]), Ok(false));
        record(&mut trace, "wyoming.run_started", 3);
        record(&mut trace, "run.started", 3);
        record(&mut trace, "mic.completed", 3);
        assert_eq!(run_evidence(&trace.as_bytes()[baseline..]), Ok(true));
        trace.push('{');
        assert_eq!(run_evidence(&trace.as_bytes()[baseline..]), Ok(false));
    }

    #[test]
    fn a2_wake_socket_status_requires_an_established_local_stream() {
        let socket = echo_device::WYOMING_SOCKET;
        let row = |kind, state, path| format!("0000: 00000002 00000000 00010000 {kind} {state} 1337 {path}\n");
        assert!(!satellite_connected(&row("0001", "01", socket)));
        assert!(!satellite_connected(&row("0002", "03", socket)));
        assert!(!satellite_connected(&row("0001", "03", "/data/local/other.sock")));
        assert!(satellite_connected(&row("0001", "03", socket)));
    }
}
