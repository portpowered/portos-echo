use super::*;

const READY: &str = "wake=confirmed\nlink=connected\nrun=started\n";
const START: &str = "wyoming.run_started\trun-1\t-\n";
const PLAYED: &str = "reply.played\trun-1\tplayed\n";
const FAILED: &str = "call.start_failed\t-\t-\n";

#[tokio::test(start_paused = true)]
async fn confirmation_stops_on_the_first_attributable_outcome() -> Result<()> {
    for (rows, expected) in [
        (format!("{START}{PLAYED}{FAILED}"), Ok(())),
        (
            format!("{START}{FAILED}wyoming.run_started\trun-2\t-\nreply.played\trun-2\tplayed\n"),
            Err(Failure("setup_call_start_failed")),
        ),
        (
            format!("{START}wake.dropped\trun-1\tlocal\n{PLAYED}"),
            Err(Failure("setup_wake_dropped")),
        ),
        (
            format!("{START}wake.dropped\t-\tlocal\n{PLAYED}"),
            Err(Failure("setup_wake_dropped")),
        ),
        (
            format!("{FAILED}{START}wake.dropped\trun-1\tother\nwake.dropped\t-\t-\n{PLAYED}"),
            Ok(()),
        ),
    ] {
        let projection = format!("{rows}end\n");
        let result = wait_for_reply(Instant::now() + Duration::from_secs(5), || async {
            observe_reply(evidence(READY)?, &projection)
        })
        .await;
        assert_eq!(result.map(|confirmed| assert!(confirmed.complete())), expected);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn only_admission_and_a_played_reply_in_an_open_local_run_can_confirm_before_deadline() -> Result<()> {
    for (guards, rows) in [
        ("wake=pending\nlink=pending\nrun=pending\n", String::new()),
        (
            "wake=confirmed\nlink=pending\nrun=started\n",
            format!("{START}{PLAYED}"),
        ),
        (
            "wake=confirmed\nlink=connected\nrun=pending\n",
            format!("{START}{PLAYED}"),
        ),
        (READY, PLAYED.to_owned()),
        (READY, START.to_owned()),
        (READY, format!("{START}reply.played\trun-1\tcut\n")),
        (READY, format!("{START}reply.played\trun-2\tplayed\n")),
        (
            READY,
            format!("{START}bridge.run_completed\trun-1\t-\n{PLAYED}{FAILED}"),
        ),
        (READY, format!("{START}wyoming.run_ended\trun-1\t-\n{PLAYED}")),
        (READY, format!("{START}run.ended\trun-1\t-\n{PLAYED}")),
        (READY, format!("{START}wyoming.run_started\trun-2\t-\n{PLAYED}")),
        (
            READY,
            format!("{START}endpoint.session_started\trun-1\t-\n{FAILED}{PLAYED}"),
        ),
        (READY, format!("{START}wake.dropped\trun-2\tlocal\n")),
    ] {
        let start = Instant::now();
        let projection = format!("{rows}end\n");
        let polls = std::cell::Cell::new(0);
        let result = wait_for_reply(start + Duration::from_secs(1), || async {
            polls.set(polls.get() + 1);
            observe_reply(evidence(guards)?, &projection)
        })
        .await;
        // Only a guard that never saw the wake names it unheard.
        let expected = if guards.starts_with("wake=pending") {
            "setup_wake_unheard"
        } else {
            "setup_timeout"
        };
        assert_eq!(result, Err(Failure(expected)), "{rows}");
        assert_eq!(start.elapsed(), Duration::from_secs(1));
        assert_eq!(polls.get(), 4);
    }
    Ok(())
}

/// Nobody says Computer: every read shows no wake until the deadline, which is not a generic timeout.
#[tokio::test(start_paused = true)]
async fn a_wake_wait_that_hears_no_wake_by_the_deadline_is_unheard() -> Result<()> {
    let start = Instant::now();
    let result = wait_for_reply(start + Duration::from_secs(1), || async {
        evidence("wake=pending\nlink=pending\nrun=pending\n")
    })
    .await;
    assert_eq!(result, Err(Failure("setup_wake_unheard")));
    assert_eq!(start.elapsed(), Duration::from_secs(1));
    Ok(())
}

#[test]
fn incomplete_or_private_frames_fail_closed_even_after_played_evidence() -> Result<()> {
    for raw in [
        "wake=pending\nlink=connected\nrun=started\n",
        "wake=confirmed\nlink=connected\nrun=started",
        "wake=confirmed\nlink=connected\nrun=started\nSYNTHETIC-TOKEN\n",
        "wake=confirmed\nlink=connected\nrun=started\nrun=started\n",
    ] {
        assert_eq!(evidence(raw), Err(UNAVAILABLE));
    }
    for suffix in [
        "",
        "end\nend\n",
        "reply.played\trun-01\tplayed\nend\n",
        "SYNTHETIC-TOKEN\nend\n",
    ] {
        assert_eq!(
            observe_reply(evidence(READY)?, &format!("{START}{PLAYED}{suffix}")),
            Err(UNAVAILABLE)
        );
    }
    let cursor = format!("1:2:3:{}\n", "a".repeat(64));
    assert_eq!(cursors(&format!("{cursor}{cursor}"), 2)?, [cursor.trim(); 2]);
    for raw in [
        cursor.clone(),
        format!("{cursor}{cursor}{cursor}"),
        format!("{cursor}';id\n"),
    ] {
        assert_eq!(cursors(&raw, 2), Err(UNAVAILABLE));
    }
    Ok(())
}

/// The Echo Show 5 (Android 7.1) has no awk, and the Echo Show 8's awk
/// (20121220) crashes on common constructs. The T3 projection witness runs the
/// script with an awk stub; this check also runs where that witness does not.
#[test]
fn trace_script_calls_no_awk() {
    for line in trace::SCRIPT.lines().filter(|line| !line.trim_start().starts_with('#')) {
        let mut words = line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_');
        assert!(!words.any(|word| word == "awk"), "{line}");
    }
}
