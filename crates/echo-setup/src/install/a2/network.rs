//! First install on an Echo that has never been on Wi-Fi, and the hand-over
//! to the Echo's own setup screen.
//!
//! A fresh install parks the supervisor before its reboot (ADR 0041), and a
//! parked supervisor also stops the device role that joins Wi-Fi. Setup never
//! leaves the Echo parked for lack of a network: before any account work it
//! asks the installed `doctor` for its egress probe (one TCP connect as the
//! bridge identity, which also runs while parked). When the Echo cannot reach
//! the internet, setup hands the bridge over, so its screen shows the setup
//! card and the device role serves `echo-setup wifi`, and stops with
//! `setup_wifi_required`.
use super::resume_supervisor;
use crate::{Cancellation, Failure, Result, adb::Adb};
use std::time::Duration;
use tokio::time::Instant;

/// A failed probe is asked again: a slow resolver can miss one 5 s connect.
const PROBES: usize = 3;
/// How long setup waits for the resumed device role to answer `wifi status`.
const LISTENER_WAIT: Duration = Duration::from_secs(60);
const LISTENER_POLL: Duration = Duration::from_secs(1);

#[derive(Debug, PartialEq, Eq)]
enum Egress {
    Reachable,
    Failed,
    /// No readable probe. Setup goes on: sign-in reports its own failure.
    Unknown,
}

pub(super) async fn require_egress(adb: &Adb, deadline: Instant, cancelled: &Cancellation) -> Result<()> {
    for _ in 0..PROBES {
        if cancelled.until(probe(adb)).await? != Egress::Failed {
            return Ok(());
        }
    }
    hand_over(adb, deadline).await?;
    cancelled.until(listening(adb, deadline)).await?;
    Err(Failure("setup_wifi_required"))
}

/// Hands the bridge to the Echo: carry the fork's newer credentials into a
/// release that never ran (`recarry` runs parked and never signs in or
/// prompts), then resume the supervisor. A signed-out core shows the setup
/// card (Wi-Fi, `ChatGPT`, Port OS) and waits there; `bridge.awaiting_signin`
/// keeps its slot healthy (decisions 2026-12-07). The supervisor is resumed
/// even when the park or the carry failed, so no failure leaves it parked.
pub(crate) async fn hand_over(adb: &Adb, deadline: Instant) -> Result<()> {
    let stopped = crate::setup::stop(adb, deadline).await;
    let carried = match stopped {
        Ok(()) => recarry(adb).await,
        Err(error) => Err(error),
    };
    let resumed = resume_supervisor(adb).await;
    carried.and(resumed)
}

/// Ctrl+C with no account command in flight leaves the bridge running, as a
/// setup timeout does (ADR 0041): `start` resumes a supervisor that any setup
/// step parked and is a no-op for a running one. A cancelled account command
/// reports `setup_account_cancelled` instead and keeps its park. A resume that
/// fails takes priority: the supervisor may still be parked.
pub(super) async fn resumed<T>(adb: &Adb, result: Result<T>) -> Result<T> {
    if result.as_ref().err() != Some(&Failure("setup_cancelled")) {
        return result;
    }
    // Cleanup after the operator's cancellation, bounded like `hand_back`.
    match tokio::time::timeout(Duration::from_secs(20), adb.script("start")).await {
        Ok(Ok((true, _))) => result,
        _ => Err(Failure("start_failed")),
    }
}

async fn recarry(adb: &Adb) -> Result<()> {
    match adb.script("recarry").await? {
        (true, output) if carry_receipt(&output) => Ok(()),
        _ => Err(Failure("setup_carry_failed")),
    }
}

fn carry_receipt(output: &str) -> bool {
    output
        .strip_prefix("echo-install: recarried ")
        .and_then(|count| count.strip_suffix('\n'))
        .is_some_and(|count| !count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit()))
}

async fn probe(adb: &Adb) -> Result<Egress> {
    let Ok((true, output)) = adb.script("doctor").await else {
        return Ok(Egress::Unknown);
    };
    Ok(egress(&output))
}

fn egress(doctor: &str) -> Egress {
    let mut found = doctor
        .lines()
        .filter_map(|line| line.trim_end_matches('\r').strip_prefix("egress="));
    match (found.next(), found.next()) {
        (Some("ok"), None) => Egress::Reachable,
        (Some("failed"), None) => Egress::Failed,
        _ => Egress::Unknown,
    }
}

/// Best effort: the operator's next `wifi join` then finds the listener. A
/// device role that never answers still ends in `setup_wifi_required`.
async fn listening(adb: &Adb, deadline: Instant) -> Result<()> {
    let until = deadline.min(Instant::now() + LISTENER_WAIT);
    while !crate::wifi::listening(adb).await && Instant::now() < until {
        tokio::time::sleep(LISTENER_POLL).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Egress, carry_receipt, egress};

    #[test]
    fn egress_reads_only_one_exact_doctor_verdict() {
        let doctor = "hassmic=ok\negress=failed\nclock=1\ndisk_free=2\nprocess_user=unavailable\n";
        assert_eq!(egress(doctor), Egress::Failed);
        assert_eq!(egress(&doctor.replace("egress=failed", "egress=ok")), Egress::Reachable);
        assert_eq!(egress("hassmic=ok\r\negress=ok\r\n"), Egress::Reachable);
        for unreadable in [
            "",
            "hassmic=ok\n",
            "egress=ok\negress=ok\n",
            "egress=maybe\n",
            " egress=failed\n",
        ] {
            assert_eq!(egress(unreadable), Egress::Unknown, "{unreadable:?}");
        }
    }

    #[test]
    fn carry_receipt_is_the_exact_count_line() {
        assert!(carry_receipt("echo-install: recarried 0\n"));
        assert!(carry_receipt("echo-install: recarried 2\n"));
        for refused in [
            "",
            "echo-install: recarried \n",
            "echo-install: recarried 1",
            "recarried 1\n",
        ] {
            assert!(!carry_receipt(refused), "{refused:?}");
        }
    }
}
