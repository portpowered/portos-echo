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

/// Pauses before each repeat of a failed probe. Just after boot, DNS can fail
/// fast on an Echo whose Wi-Fi works seconds later, so the probes spread over
/// about 14 s; a slow resolver can also miss one 5 s connect.
const PROBE_PAUSES: [Duration; 3] = [Duration::from_secs(2), Duration::from_secs(4), Duration::from_secs(8)];
/// Probing never pauses into the hand-over's time before the setup deadline:
/// its supervisor resume alone may take 20 s (`resumed`).
const HAND_OVER_RESERVE: Duration = Duration::from_secs(20);
/// How long setup waits for the resumed device role to answer `wifi status`.
const LISTENER_WAIT: Duration = Duration::from_secs(60);
const LISTENER_POLL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Egress {
    Reachable,
    Failed,
    /// No readable probe. Setup goes on: sign-in reports its own failure.
    Unknown,
}

pub(super) async fn require_egress(adb: &Adb, deadline: Instant, cancelled: &Cancellation) -> Result<()> {
    if cancelled.until(egress_within(deadline, || probe(adb))).await? {
        return Ok(());
    }
    hand_over(adb, deadline).await?;
    cancelled.until(listening(adb, deadline)).await?;
    Err(Failure("setup_wifi_required"))
}

/// Probes until one does not fail, pausing between tries. A pause that would
/// reach the hand-over's reserve before the setup deadline ends the probing.
/// False when every probe failed.
async fn egress_within<F>(deadline: Instant, mut probe: impl FnMut() -> F) -> Result<bool>
where
    F: std::future::Future<Output = Result<Egress>>,
{
    let mut pauses = PROBE_PAUSES.iter();
    loop {
        if probe().await? != Egress::Failed {
            return Ok(true);
        }
        match pauses.next() {
            Some(pause) if Instant::now() + *pause + HAND_OVER_RESERVE < deadline => {
                tokio::time::sleep(*pause).await;
            }
            _ => return Ok(false),
        }
    }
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
    use super::{Egress, carry_receipt, egress, egress_within};
    use std::time::Duration;
    use tokio::time::Instant;

    /// The instants, in seconds from the start, at which each probe ran.
    async fn probes(deadline: u64, verdicts: &[Egress]) -> (bool, Vec<u64>) {
        let start = Instant::now();
        let mut seen = Vec::new();
        let mut verdicts = verdicts.iter();
        let reachable = egress_within(start + Duration::from_secs(deadline), || {
            seen.push(start.elapsed().as_secs());
            std::future::ready(Ok(verdicts.next().copied().unwrap_or(Egress::Failed)))
        })
        .await
        .unwrap();
        (reachable, seen)
    }

    #[tokio::test(start_paused = true)]
    async fn failed_probes_back_off_within_the_setup_deadline() {
        assert_eq!(probes(600, &[]).await, (false, vec![0, 2, 6, 14]));
        let late_wifi = [Egress::Failed, Egress::Failed, Egress::Reachable];
        assert_eq!(probes(600, &late_wifi).await, (true, vec![0, 2, 6]));
        assert_eq!(probes(600, &[Egress::Unknown]).await, (true, vec![0]));
        // The 8 s pause after the probe at 6 s would reach the 20 s hand-over reserve of a 27 s deadline.
        assert_eq!(probes(27, &[]).await, (false, vec![0, 2, 6]));
    }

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
