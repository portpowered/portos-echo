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
        assert_eq!(result, Err(Failure("setup_timeout")), "{rows}");
        assert_eq!(start.elapsed(), Duration::from_secs(1));
        assert_eq!(polls.get(), 4);
    }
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

/// The Echo's /system/bin/awk (version 20121220) segfaults or stops with "illegal
/// jump type" on user functions, `return`, `substr()`, unary `!` and unary minus.
/// Hosted CI runs a modern awk, so refuse them in every awk program of the script.
#[test]
fn trace_awk_programs_avoid_constructs_the_echo_awk_cannot_run() {
    let mut programs = Vec::new();
    let mut lines = trace::SCRIPT.lines();
    while let Some(line) = lines.next() {
        if line.contains("awk ") && line.ends_with('\'') {
            let mut program = String::new();
            for line in lines.by_ref() {
                program.push_str(line.split('\'').next().unwrap_or_default());
                program.push('\n');
                if line.contains('\'') {
                    break;
                }
            }
            programs.push(program);
        }
    }
    assert_eq!(programs.len(), 2);
    for program in &programs {
        let words: Vec<_> = program
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .collect();
        for word in ["function", "func", "return", "substr"] {
            assert!(!words.contains(&word), "awk {word}");
        }
        let bytes = program.as_bytes();
        for (at, &byte) in bytes.iter().enumerate() {
            let next = bytes.get(at + 1).copied().unwrap_or(b' ');
            assert!(byte != b'!' || matches!(next, b'=' | b'~'), "awk unary !");
            let operand = next.is_ascii_alphanumeric() || matches!(next, b'_' | b'$' | b'(');
            let before = bytes[..at].iter().rev().find(|b| !b.is_ascii_whitespace()).copied();
            let unary = before.is_none_or(|before| b"=(,?:<>&|+*%".contains(&before));
            assert!(byte != b'-' || !operand || !unary, "awk unary -");
        }
    }
}
