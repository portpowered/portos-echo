//! The private loopback namespace each case runs in, and the bridge it runs as hassmic.

use std::{
    env, fs, io, os::unix::process::CommandExt, path::Path, process::Command, sync::mpsc::sync_channel, thread,
    time::Duration,
};

const NETNS: &str = "ECHO_DEVICE_T3_PARENT_NETNS";
/// Inside nextest's 30 s slow-timeout, which kills without printing the case's stderr.
const CASE_DEADLINE: Duration = Duration::from_secs(25);
const REAP_DEADLINE: Duration = Duration::from_secs(5);

pub(super) fn isolated(test: &str, run: impl FnOnce()) {
    let current = fs::read_link("/proc/self/ns/net").unwrap();
    if let Some(parent) = env::var_os(NETNS) {
        assert_ne!(current.as_os_str(), parent);
        let devices = fs::read_to_string("/proc/self/net/dev").unwrap();
        let interfaces: Vec<_> = devices
            .lines()
            .skip(2)
            .filter_map(|line| line.split_once(':').map(|(name, _)| name.trim()))
            .collect();
        assert_eq!(interfaces, ["lo"]);
        run();
        return;
    }
    let mut child = Command::new("unshare")
        .args([
            "--user",
            "--map-root-user",
            "--net",
            "--",
            "/bin/sh",
            "-c",
            "ip link set lo up && exec \"$@\"",
            "sh",
        ])
        .arg(env::current_exe().unwrap())
        .args(["--exact", test, "--ignored", "--nocapture"])
        .env(NETNS, current)
        // Its own group, so a deadline also ends the satellite the case started.
        .process_group(0)
        .spawn()
        .unwrap();
    let group = child.id();
    let (exited, exit) = sync_channel(1);
    thread::spawn(move || {
        let _ = exited.send(child.wait());
    });
    let status = exit
        .recv_timeout(CASE_DEADLINE)
        .map_err(|_| {
            let killed = Command::new("kill")
                .args(["-KILL", "--", &format!("-{group}")])
                .status();
            let reaped = exit.recv_timeout(REAP_DEADLINE);
            format!(
                "{test} inside the loopback namespace did not exit within {CASE_DEADLINE:?}; killed its \
                 process group {group} ({killed:?}, reaped {reaped:?}); its own output is above"
            )
        })
        .expect("namespaced case deadline")
        .unwrap();
    assert!(
        status.success(),
        "{test} inside the loopback namespace exited with {status}"
    );
}

/// Names the prebuilt bridge `hassmic` in the case's directory by a hard link. A copy wrote the
/// whole debug executable (about 780 MB) once per case: four side by side on a loaded runner
/// queued behind the disk's writeback and could spend all 30 s there before the satellite started.
pub(super) fn stage_bridge(bridge: &Path, alias: &Path) {
    match fs::hard_link(bridge, alias) {
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => fs::copy(bridge, alias).map(drop),
        linked => linked,
    }
    .map_err(|error| format!("prebuilt {}: {error}", bridge.display()))
    .expect("stage the prebuilt bridge ELF as hassmic");
}
