//! T3 controlled supervision using isolated child processes and a paused host clock.

mod boot_assembled;
mod boot_device_saved;
mod boot_device_services;
mod boot_firewall;
mod boot_screen_install;
mod fake;
mod filter_fixture;

use echo_boot::{Identity, Role, Slot, Stop, supervise};
use fake::Fake;

const DEVICE: Identity = Identity {
    uid: 1000,
    real_gid: 3990,
    effective_gid: 1000,
    groups: &[1000, 1005, 3003, 1004, 1002],
    domain: Some("u:r:hassmic:s0"),
};
const CORE: Identity = Identity {
    uid: 9999,
    real_gid: 3990,
    effective_gid: 3990,
    groups: &[3990, 3003, 1004],
    domain: None,
};

fn fixture_result<T, E: std::fmt::Debug>(result: std::result::Result<T, E>) -> T {
    result.unwrap_or_else(|error| unreachable!("boot fixture error: {error:?}"))
}

#[test]
fn boot_supervision_restarts_each_role_ten_times() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.json");
    let mut host = Fake::new(&path, 652_000);
    for n in 0..10 {
        host.exits.push((61_000 + n * 65_000, Role::Device));
        host.exits.push((62_000 + n * 65_000, Role::Core));
    }
    supervise(&mut host).unwrap();
    for (role, first, identity) in [(Role::Device, 61_000, DEVICE), (Role::Core, 62_000, CORE)] {
        let restarted: Vec<_> = (0..10).map(|n| first + n * 65_000 + 3_000).collect();
        assert_eq!(host.times(role), [vec![0], restarted].concat());
        let exits: Vec<_> = host
            .stops
            .iter()
            .filter(|stop| stop.1 == role && stop.2 == Stop::Exited)
            .collect();
        assert_eq!(exits.len(), 10);
        assert!(exits.iter().all(|stop| stop.3 == "exit status: 7"));
        assert!(
            host.starts
                .iter()
                .filter(|start| start.1 == role)
                .all(|start| start.3 == identity)
        );
    }
    assert_eq!(host.logs.iter().filter(|log| log.starts_with("start ")).count(), 22);
    assert_eq!(host.logs.iter().filter(|log| log.starts_with("exit ")).count(), 22);
}

#[test]
fn boot_supervision_falls_back_after_three_deadlines_and_resets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.json");
    let mut host = Fake::new(&path, 250_000);
    host.ready_current = false;
    supervise(&mut host).unwrap();
    assert_eq!(host.times(Role::Core), [0, 63_000, 126_000, 189_000]);
    assert_eq!(host.times(Role::Device), [0, 189_000]);
    assert_eq!(
        host.tries,
        [(0, 0), (60_000, 1), (123_000, 2), (186_000, 3), (249_000, 0)]
    );
    assert_eq!(
        host.starts
            .iter()
            .filter(|s| s.2 == Slot::Previous)
            .map(|s| s.1)
            .collect::<Vec<_>>(),
        [Role::Device, Role::Core]
    );
    assert_eq!(host.stops.iter().filter(|stop| stop.2 == Stop::SwitchSlot).count(), 1);
    assert_eq!(
        host.logs
            .iter()
            .filter(|line| line.starts_with("fallback "))
            .collect::<Vec<_>>(),
        [&format!("fallback {} {}", "a".repeat(64), "b".repeat(64))]
    );
    assert_eq!(host.journal().slot(), Slot::Previous);

    // A previous release that never reports ready keeps the fallback's three
    // tries; an update's new current still starts on a fresh journal.
    let mut fell_back = serde_json::to_value(host.journal()).unwrap();
    fell_back["failed_tries"] = 3.into();
    std::fs::write(&path, serde_json::to_vec(&fell_back).unwrap()).unwrap();
    let mut promoted = Fake::new(&path, 1000);
    promoted.current = "c".repeat(64);
    supervise(&mut promoted).unwrap();
    assert_eq!(
        promoted.starts.iter().map(|s| s.2).collect::<Vec<_>>(),
        [Slot::Current, Slot::Current]
    );
    assert_eq!(promoted.journal().slot(), Slot::Current);
    assert_eq!(promoted.journal().failed_tries(), 0);
}

#[test]
fn boot_supervision_stabilizes_a_core_awaiting_signin_but_charges_a_silent_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.json");
    let mut silent = Fake::new(&path, 125_000);
    silent.ready_current = false;
    supervise(&mut silent).unwrap();
    assert_eq!(silent.times(Role::Core), [0, 63_000]);
    assert_eq!(silent.tries, [(0, 0), (60_000, 1), (123_000, 2)]);
    let timeouts = silent
        .stops
        .iter()
        .filter(|stop| stop.1 == Role::Core && stop.2 == Stop::Timeout);
    assert_eq!(timeouts.count(), 2);

    // Signed out, the same build stays up past the deadline and clears both tries.
    let mut waiting = Fake::new(&path, 61_000);
    waiting.current_receipt = r#"{"event":"bridge.awaiting_signin"}"#;
    supervise(&mut waiting).unwrap();
    assert_eq!(waiting.times(Role::Core), [0]);
    assert_eq!(waiting.tries, [(0, 2), (60_000, 0)]);
    assert!(waiting.stops.iter().all(|stop| stop.2 == Stop::Shutdown));
    assert_eq!(waiting.journal().slot(), Slot::Current);
}

#[test]
fn boot_supervision_counts_interrupted_attempt_once_and_honors_exact_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.json");
    let mut interrupted = Fake::new(&path, 200);
    supervise(&mut interrupted).unwrap();
    assert_eq!(interrupted.journal().failed_tries(), 0);

    let mut restarted = Fake::new(&path, 60_100);
    restarted.samples = vec![59_999, 60_000];
    supervise(&mut restarted).unwrap();
    assert_eq!(restarted.tries, [(0, 1), (60_000, 0)]);
    assert_eq!(restarted.journal().failed_tries(), 0);
    let mut verified = Fake::new(&path, 100);
    verified.parked = Some((0, 1000));
    supervise(&mut verified).unwrap();
    assert_eq!(verified.journal().failed_tries(), 0);
    assert_eq!(verified.acks, [(0, true)]);
}

/// A release that stabilized once is proven (`layout::PROVEN`). Unplugs, OOM
/// kills and slow starts on a loaded Echo Show 5 restart it without a try, so
/// it is never demoted. A release still on trial falls back after three
/// interrupted starts, as before, and a fallback's ready previous release
/// proves nothing about the current one.
#[test]
fn boot_supervision_charges_no_tries_to_a_proven_release() {
    fn attempt(host: &mut Fake<'_>) -> bool {
        serde_json::to_value(host.journal()).unwrap()["attempt_in_progress"] == true
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.json");
    let proven = dir.path().join("proven.sha256");
    let mut first = Fake::new(&path, 60_100);
    supervise(&mut first).unwrap();
    assert_eq!(std::fs::read_to_string(&proven).unwrap(), "a".repeat(64));

    let mut unplugged = Fake::new(&path, 200);
    let mut killed = Fake::new(&path, 3_200);
    killed.exits = vec![(100, Role::Core)];
    let mut slow = Fake::new(&path, 60_100);
    slow.ready_current = false;
    for host in [&mut unplugged, &mut killed, &mut slow, &mut Fake::new(&path, 200)] {
        supervise(host).unwrap();
        assert_eq!(host.tries, [(0, 0)]);
        assert_eq!((host.journal().slot(), attempt(host)), (Slot::Current, false));
    }
    assert_eq!(killed.times(Role::Core), [0, 3_100]);
    assert!(slow.stops.iter().any(|stop| stop.2 == Stop::Timeout));

    // An unreadable record proves nothing: the release is on trial, and boot runs.
    std::fs::write(&proven, b"not a digest").unwrap();
    let mut unproven = Fake::new(&path, 200);
    supervise(&mut unproven).unwrap();
    assert!(attempt(&mut unproven));

    // A new release on trial: three interrupted starts, then the fourth boot falls back.
    std::fs::write(&proven, "a".repeat(64)).unwrap();
    for tries in [0, 1, 2] {
        let mut trial = Fake::new(&path, 200);
        trial.current = "c".repeat(64);
        supervise(&mut trial).unwrap();
        assert_eq!(trial.journal().failed_tries(), tries);
    }
    let mut fallen = Fake::new(&path, 60_100);
    fallen.current = "c".repeat(64);
    supervise(&mut fallen).unwrap();
    assert!(fallen.starts.iter().all(|start| start.2 == Slot::Previous));
    assert_eq!(fallen.journal().slot(), Slot::Previous);
    assert_eq!(std::fs::read_to_string(&proven).unwrap(), "a".repeat(64));
}

#[test]
fn boot_supervision_classifies_exits_at_the_stability_boundary() {
    for (exit_at, observed_at, ready, report_exit_time, slot, tries) in [
        (59_999, 59_999, true, true, Slot::Previous, 3),
        (59_999, 60_000, true, false, Slot::Previous, 3),
        (59_999, 60_000, true, true, Slot::Previous, 3),
        (60_000, 60_000, false, true, Slot::Previous, 3),
        (60_000, 60_000, true, true, Slot::Current, 0),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let mut seed = Fake::new(&path, 3_300);
        seed.exits = vec![(100, Role::Core), (3_200, Role::Core)];
        supervise(&mut seed).unwrap();
        assert_eq!(seed.journal().failed_tries(), 2);

        let mut host = Fake::new(&path, observed_at + 3_100);
        host.ready_current = ready;
        host.report_exit_time = report_exit_time;
        host.samples = vec![observed_at];
        host.exits = vec![(exit_at, Role::Core)];
        supervise(&mut host).unwrap();

        assert_eq!(host.times(Role::Core), [0, observed_at + 3_000]);
        assert_eq!(
            host.stops[0],
            (observed_at, Role::Core, Stop::Exited, "exit status: 7".into())
        );
        assert_eq!(host.tries, [(0, 2), (observed_at, tries)]);
        assert_eq!(host.journal().slot(), slot);
        assert_eq!(host.journal().failed_tries(), tries);
        let device_starts = if slot == Slot::Current {
            vec![0]
        } else {
            vec![0, observed_at + 3_000]
        };
        assert_eq!(host.times(Role::Device), device_starts);
    }
}

#[test]
fn boot_supervision_parks_until_marker_is_removed_without_charging() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.json");
    let mut host = Fake::new(&path, 220_000);
    host.parked = Some((20_000, 155_000));
    supervise(&mut host).unwrap();
    assert_eq!(host.acks, [(0, false), (20_000, true), (155_000, false)]);
    assert_eq!(host.times(Role::Core), [0, 155_000]);
    assert_eq!(host.times(Role::Device), [0, 155_000]);
    assert_eq!(
        host.stops
            .iter()
            .filter(|stop| stop.2 == Stop::Requested)
            .map(|stop| stop.0)
            .collect::<Vec<_>>(),
        [20_000, 20_000]
    );
    assert_eq!(host.tries, [(0, 0)]);
}

#[test]
fn boot_supervision_parks_during_backoff_and_reopens_a_stopped_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.json");
    let mut host = Fake::new(&path, 10_100);
    host.exits = vec![(100, Role::Core), (3200, Role::Core)];
    host.parked = Some((4000, 10_000));
    supervise(&mut host).unwrap();
    assert_eq!(host.times(Role::Core), [0, 3100, 10_000]);
    assert_eq!(host.tries, [(0, 0), (100, 1), (3200, 2)]);
    assert_eq!(host.acks, [(0, false), (4000, true), (10_000, false)]);

    let mut stopped = Fake::new(&path, 1000);
    stopped.parked = Some((0, 2000));
    supervise(&mut stopped).unwrap();
    assert_eq!(stopped.starts.as_slice(), &[]);
    assert_eq!(stopped.journal().failed_tries(), 2);

    let mut reopened = Fake::new(&path, 200);
    supervise(&mut reopened).unwrap();
    assert_eq!(reopened.times(Role::Core), [0]);
    assert_eq!(reopened.journal().failed_tries(), 2);
}

#[test]
fn boot_supervision_quick_exit_backoff_caps_and_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.json");
    let delays = [
        3_000, 6_000, 12_000, 24_000, 48_000, 96_000, 192_000, 300_000, 300_000, 3_000,
    ];
    let mut start = 0;
    let mut expected = vec![start];
    let mut host = Fake::new(&path, 1);
    for (index, delay) in delays.into_iter().enumerate() {
        let elapsed = if index == 9 { 60_000 } else { 100 };
        host.exits.push((start + elapsed, Role::Device));
        start += elapsed + delay;
        expected.push(start);
    }
    host.end = start + 100;
    supervise(&mut host).unwrap();
    assert_eq!(host.times(Role::Device), expected);
    assert_eq!(host.times(Role::Core), [0]);
}

/// A slow or refused launch (a cold exec on the Echo Show 5 missed its
/// deadline) is retried on the core's backoff and charged once per try, while
/// the device role (Wi-Fi) stays up. Boot keeps running, so init does not
/// restart it and the next supervisor does not charge the same try again.
#[test]
fn boot_supervision_retries_a_failed_launch_on_backoff_and_charges_it_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.json");
    let mut host = Fake::new(&path, 3_100);
    host.deny = Some((Role::Core, u64::MAX));
    supervise(&mut host).unwrap();
    assert_eq!(host.tries, [(0, 0), (0, 1), (3_000, 2)]);
    assert_eq!(host.times(Role::Device), [0]);
    assert_eq!(host.times(Role::Core), Vec::<u64>::new());
    let timeouts = host
        .logs
        .iter()
        .filter(|log| *log == "exit core Shutdown role setup timed out");
    assert_eq!(timeouts.count(), 2);

    let mut restarted = Fake::new(&path, 60_100);
    supervise(&mut restarted).unwrap();
    assert_eq!(restarted.tries, [(0, 2), (60_000, 0)]);
    assert_eq!(restarted.times(Role::Core), [0]);
}

#[test]
fn boot_supervision_bad_layout_and_privileges_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.json");
    let mut host = Fake::new(&path, 150);
    host.stuck = Some(Role::Core);
    assert_eq!(supervise(&mut host), Err("role did not exit"));
    assert_eq!(host.times(Role::Core), Vec::<u64>::new());
    assert_eq!(host.stops.iter().map(|stop| stop.1).collect::<Vec<_>>(), [Role::Device]);

    std::fs::write(&path, b"{invalid").unwrap();
    let mut corrupt = Fake::new(&path, 200);
    assert_eq!(supervise(&mut corrupt), Err("invalid selection journal"));
    assert_eq!(corrupt.starts.as_slice(), &[]);
}

/// A first install keeps no previous release. Exhausted tries keep the
/// current one on trial instead of stopping boot, so init does not restart
/// boot into the same refusal and the device role (Wi-Fi) keeps running.
#[test]
fn boot_supervision_retries_current_without_a_previous_release() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.json");
    let mut host = Fake::new(&path, 200_000);
    host.ready_current = false;
    host.previous = None;
    supervise(&mut host).unwrap();
    assert_eq!(host.times(Role::Core), [0, 63_000, 126_000, 189_000]);
    assert_eq!(host.times(Role::Device), [0]);
    assert_eq!(
        host.tries,
        [(0, 0), (60_000, 1), (123_000, 2), (186_000, 3), (186_000, 2)]
    );
    assert_eq!(
        host.logs.iter().filter(|line| line.starts_with("no fallback ")).count(),
        1
    );
    assert!(host.stops.iter().all(|stop| stop.2 != Stop::SwitchSlot));
    assert_eq!(host.journal().slot(), Slot::Current);

    // The journal a crash-looping boot left behind: three tries, no previous.
    let mut exhausted = serde_json::to_value(host.journal()).unwrap();
    exhausted["failed_tries"] = 3.into();
    exhausted["attempt_in_progress"] = false.into();
    std::fs::write(&path, serde_json::to_vec(&exhausted).unwrap()).unwrap();
    let mut again = Fake::new(&path, 1000);
    again.previous = None;
    supervise(&mut again).unwrap();
    assert_eq!(again.times(Role::Core), [0]);
    assert_eq!(again.journal().failed_tries(), 2);
}

/// The exec role (ADR 0049) follows a started core that asks for it, restarts
/// on its own backoff without charging the binary, and stops with the core.
#[test]
fn boot_supervision_runs_the_exec_role_beside_the_core_only_when_asked() {
    const EXEC: Identity = Identity {
        uid: 2000,
        real_gid: 2000,
        effective_gid: 2000,
        groups: &[2000, 3003, 9999],
        domain: None,
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.json");
    let mut off = Fake::new(&path, 5_000);
    off.exits = vec![(1_000, Role::Exec)];
    supervise(&mut off).unwrap();
    assert_eq!(off.times(Role::Exec), Vec::<u64>::new());

    std::fs::remove_file(&path).unwrap();
    let mut host = Fake::new(&path, 8_100);
    host.exec = true;
    host.exits = vec![(1_000, Role::Exec), (5_000, Role::Core)];
    supervise(&mut host).unwrap();
    assert_eq!(host.times(Role::Exec), [0, 4_000, 8_000]);
    assert_eq!(host.times(Role::Core), [0, 8_000]);
    assert!(
        host.starts
            .iter()
            .filter(|start| start.1 == Role::Exec)
            .all(|start| start.3 == EXEC)
    );
    let exec_stops: Vec<_> = host
        .stops
        .iter()
        .filter(|stop| stop.1 == Role::Exec)
        .map(|stop| (stop.0, stop.2, stop.3.as_str()))
        .collect();
    assert_eq!(
        exec_stops,
        [
            (1_000, Stop::Exited, "exit status: 7"),
            (5_000, Stop::Requested, "exit status: 0"),
            (8_100, Stop::Shutdown, "exit status: 0")
        ]
    );
    assert_eq!(host.tries, [(0, 0), (5_000, 1)], "only the core's exit is charged");
}

#[test]
fn boot_supervision_receipt_requires_a_complete_bounded_line_from_this_child() {
    use std::sync::OnceLock;
    let mut output = "x".repeat(4096);
    output.push_str("{\"event\":\"bridge.ready\"}\n{\"event\":\"bridge.ready\"}");
    let receipt = OnceLock::new();
    super::receipt::drain(output.as_bytes(), &receipt).unwrap();
    assert_eq!(receipt.get(), None);
    let new_pipe = OnceLock::new();
    super::receipt::drain(b"{\"event\":\"bridge.ready\"}\n".as_slice(), &new_pipe).unwrap();
    assert!(new_pipe.get().is_some());
    assert_eq!(receipt.get(), None);
    for (line, accepted) in [
        ("{\"event\":\"bridge.awaiting_signin\"}\n", true),
        ("{\"event\":\"auth.relink_required\"}\n", false),
    ] {
        let pipe = OnceLock::new();
        super::receipt::drain(line.as_bytes(), &pipe).unwrap();
        assert_eq!(pipe.get().is_some(), accepted);
    }
}
