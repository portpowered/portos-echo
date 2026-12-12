use super::*;
use std::cell::Cell;

fn success() -> std::process::ExitStatus {
    #[cfg(unix)]
    use std::os::unix::process::ExitStatusExt;
    std::process::ExitStatus::from_raw(0)
}

struct Fake<'a> {
    time: &'a Cell<u64>,
    ready_at: u64,
    kills: usize,
    waits: usize,
    fail_wait: bool,
}

impl ReapChild for Fake<'_> {
    fn exited(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        self.waits += 1;
        if self.fail_wait {
            return Err(std::io::Error::other("private wait failure"));
        }
        Ok((self.time.get() >= self.ready_at || self.kills == 1).then(success))
    }
    fn force(&mut self) -> std::io::Result<()> {
        assert_eq!(self.time.get(), 5000);
        self.kills += 1;
        Ok(())
    }
}

#[test]
fn grace_collects_delayed_exit_or_forces_only_at_exact_deadline() {
    for ready_at in [4999, u64::MAX] {
        let time = Cell::new(0);
        let mut child = Fake {
            time: &time,
            ready_at,
            kills: 0,
            waits: 0,
            fail_wait: false,
        };
        let result = stop_with(
            &mut child,
            CLEANUP,
            false,
            || Duration::from_millis(time.get()),
            || {
                time.set(time.get() + 1);
            },
        );
        assert_eq!(result, Ok((success(), ready_at == u64::MAX)));
        assert_eq!(child.kills, usize::from(ready_at == u64::MAX));
        assert_eq!(child.waits, if ready_at == 4999 { 5000 } else { 5002 });
    }
}

#[test]
fn collected_exit_never_kills_and_wait_failure_never_claims_reaping() {
    let time = Cell::new(0);
    let mut child = Fake {
        time: &time,
        ready_at: 0,
        kills: 0,
        waits: 0,
        fail_wait: false,
    };
    assert_eq!(
        stop_with(&mut child, Duration::ZERO, false, || Duration::ZERO, || {}),
        Ok((success(), false))
    );
    assert_eq!((child.kills, child.waits), (0, 1));
    child.fail_wait = true;
    assert_eq!(
        stop_with(&mut child, CLEANUP, false, || Duration::ZERO, || {}),
        Err("cleanup: cannot reap owned child".into())
    );
    assert_eq!((child.kills, child.waits), (0, 2));
}

// T3: actual local pipe/exit-status boundary; no runtime compilation or sleeps.
#[test]
#[allow(clippy::disallowed_methods, reason = "Host time for test")]
fn t3_pending_drop_closes_stdin_collects_status_and_joins_reader() {
    let python = "python3";
    let mut pending = Pending::start(
        Path::new(python),
        &[
            "-c".into(),
            "import sys; print('ready', flush=True); sys.stdin.buffer.read(); sys.stdout.buffer.write(b'exit')".into(),
        ],
        Instant::now() + Duration::from_secs(20),
        None,
    )
    .unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    pending.collected = Some(send);
    drop(pending);
    assert_eq!(receive.try_recv().unwrap(), success());
}

#[test]
fn t3_success_retains_exact_stdout_and_nonzero_stays_sanitized() {
    let python = Path::new("python3");
    assert_eq!(
        bytes(
            python,
            &[
                "-c".into(),
                "import sys; sys.stdout.buffer.write(b'exact\\x00bytes')".into()
            ]
        ),
        Ok(b"exact\0bytes".to_vec())
    );
    assert_eq!(
        bytes(python, &["-c".into(), "print('private'); raise SystemExit(7)".into()]),
        Err("selected tool failed or exceeded output limit; child output discarded".into())
    );
}
