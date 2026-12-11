//! Stops every process of the fork before its data is recorded.
//!
//! `ctl.stop hassmic` ends init's service, but the fork's bridge launcher
//! starts the bridge in its own session (`setsid`), and hassmic forks helpers
//! that init does not track. A process runs fork code when its executable is
//! under a fork root. Every process sharing a session or process group with
//! one is part of the same tree, including the shells that would restart it.
use std::{collections::BTreeSet, fs, path::Path, time::Duration};

use echo_boot::Result;
use echo_core_api::{Clock, SystemClock};
use rustix::process::{Pid, Signal, kill_process};

/// Executables the fork installs; A2 lives under `/data/local/echo/`.
pub(super) const ROOTS: [&str; 2] = ["/data/local/hassmic/", "/data/local/echo-bridge/"];

struct Process {
    pid: i32,
    group: i32,
    session: i32,
    fork: bool,
}

/// Kills the fork's process tree and waits until none of it is left.
/// Returns how many processes it signalled.
pub(super) fn stop(proc: &Path, roots: &[&str], deadline: Duration) -> Result<usize> {
    let own = std::process::id().cast_signed();
    // init's group and session, and the installer's own, are never the fork's.
    let (own_group, own_session) = own_ids().ok_or("read installer session")?;
    let kept = |id: i32| id <= 1 || id == own_group || id == own_session;
    let until = SystemClock.now().monotonic + deadline;
    let mut groups = BTreeSet::new();
    let mut sessions = BTreeSet::new();
    let mut signalled = BTreeSet::new();
    loop {
        let processes = scan(proc, roots)?;
        for process in processes.iter().filter(|process| process.fork) {
            if !kept(process.group) {
                groups.insert(process.group);
            }
            if !kept(process.session) {
                sessions.insert(process.session);
            }
        }
        let remaining: Vec<_> = processes
            .iter()
            .filter(|process| {
                process.pid != own
                    && process.pid > 1
                    && (process.fork || groups.contains(&process.group) || sessions.contains(&process.session))
            })
            .collect();
        if remaining.is_empty() {
            return Ok(signalled.len());
        }
        if SystemClock.now().monotonic >= until {
            return Err("fork processes still running");
        }
        for process in remaining {
            if let Some(pid) = Pid::from_raw(process.pid) {
                // A process that exited since the scan is already gone.
                let _ = kill_process(pid, Signal::KILL);
                signalled.insert(process.pid);
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn own_ids() -> Option<(i32, i32)> {
    let stat = fs::read_to_string("/proc/self/stat").ok()?;
    parse_stat(&stat).map(|(_, group, session)| (group, session))
}

fn scan(proc: &Path, roots: &[&str]) -> Result<Vec<Process>> {
    let mut processes = Vec::new();
    for entry in fs::read_dir(proc).map_err(|_| "read fork processes")? {
        let Ok(entry) = entry else { continue };
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<i32>().ok()) else {
            continue;
        };
        let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some((state, group, session)) = parse_stat(&stat) else {
            continue;
        };
        // Zombies and kernel threads hold no fork code and cannot be killed.
        if matches!(state, 'Z' | 'X') || group <= 0 || session <= 0 {
            continue;
        }
        let fork = fs::read_link(entry.path().join("exe"))
            .ok()
            .and_then(|exe| exe.to_str().map(|exe| roots.iter().any(|root| exe.starts_with(root))))
            .unwrap_or(false);
        processes.push(Process {
            pid,
            group,
            session,
            fork,
        });
    }
    Ok(processes)
}

/// State, process group and session from `/proc/PID/stat`. The command name
/// may hold spaces and parentheses, so fields start after the last `)`.
fn parse_stat(stat: &str) -> Option<(char, i32, i32)> {
    let mut fields = stat.get(stat.rfind(')')? + 1..)?.split_ascii_whitespace();
    let state = fields.next()?.chars().next()?;
    let _parent = fields.next()?;
    let group = fields.next()?.parse().ok()?;
    let session = fields.next()?.parse().ok()?;
    Some((state, group, session))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::{
        fs,
        io::Write as _,
        os::unix::fs::PermissionsExt,
        path::Path,
        process::{Child, Command},
        time::Duration,
    };

    use super::{parse_stat, stop};

    fn alive(child: &mut Child) -> bool {
        child.try_wait().is_ok_and(|status| status.is_none())
    }

    #[test]
    fn t3_a2_device_install_parses_stat_with_odd_command_names() {
        assert_eq!(parse_stat("42 (a) b (c)) S 1 40 30 0 -1"), Some(('S', 40, 30)));
        assert_eq!(parse_stat("42 (sh) Z 1 40 30"), Some(('Z', 40, 30)));
        assert_eq!(parse_stat("42 sh S 1 40 30"), None);
    }

    /// A fork-like tree: a restart loop and its child in one session, and a
    /// bridge its launcher moved into a session of its own. An unrelated
    /// process outside the fork root survives.
    #[test]
    fn t3_a2_device_install_stops_the_whole_fork_tree() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("fork/");
        fs::create_dir_all(&root).unwrap();
        // A copied shell stands in for the fork's executable: multicall
        // coreutils pick the utility from argv[0], so a copied `sleep` may not run.
        let bridge = root.join("bridge");
        fs::copy("/bin/sh", &bridge).unwrap();
        fs::set_permissions(&bridge, fs::Permissions::from_mode(0o755)).unwrap();
        let bridge = bridge.to_str().unwrap();
        let roots = [root.to_str().unwrap()];
        let run = format!("'{bridge}' -c 'while :; do sleep 1; done'");

        // The supervisor loop's own session: it restarts the bridge, and
        // launches a second bridge that escapes with setsid.
        let mut tree = Command::new("setsid")
            .args(["sh", "-c", &format!("setsid {run} & while :; do {run}; done")])
            .spawn()
            .unwrap();
        let mut bystander = Command::new("sleep").arg("300").spawn().unwrap();
        // Ready when both bridges run: one in the loop's session, one in its own.
        // A bridge's forked child shows the bridge's executable until it execs
        // `sleep`, so counting processes would pass on one bridge and its child.
        for _ in 0..500 {
            if sessions(roots[0]) >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(sessions(roots[0]) >= 2, "fixture tree did not start");

        let signalled = stop(Path::new("/proc"), &roots, Duration::from_secs(10)).unwrap();
        let _ = tree.wait();

        assert!(signalled >= 3, "signalled {signalled}");
        assert_eq!(count(roots[0]), 0);
        assert!(alive(&mut bystander));
        assert_eq!(stop(Path::new("/proc"), &roots, Duration::from_secs(1)), Ok(0));
        bystander.kill().unwrap();
        let _ = bystander.wait();
        writeln!(
            std::io::stdout(),
            "signalled={signalled} remaining=0 bystander_alive=true"
        )
        .unwrap();
    }

    /// `/proc` entries of processes whose executable is under `root`.
    fn running(root: &str) -> impl Iterator<Item = fs::DirEntry> {
        fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(move |entry| {
                fs::read_link(entry.path().join("exe"))
                    .is_ok_and(|exe| exe.to_str().is_some_and(|exe| exe.starts_with(root)))
            })
    }

    fn count(root: &str) -> usize {
        running(root).count()
    }

    /// Distinct sessions of the processes under `root`.
    fn sessions(root: &str) -> usize {
        running(root)
            .filter_map(|entry| fs::read_to_string(entry.path().join("stat")).ok())
            .filter_map(|stat| parse_stat(&stat).map(|(_, _, session)| session))
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    }
}
