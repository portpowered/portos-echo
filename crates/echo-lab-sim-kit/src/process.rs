use std::path::Path;
use std::process::Stdio;

use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
mod diagnostic;
mod line;
pub mod witness;

// echo-lab's sim tests share these owners; the kit's tests include the same file.
#[cfg(test)]
pub(crate) mod owners {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../echo-lab/tests/sim_support/owners.rs"
    ));
}

pub struct Process {
    child: Child,
    input: Option<ChildStdin>,
    output: ChildStdout,
    pending: Vec<u8>,
    status: Option<std::process::ExitStatus>,
    stopping: Option<(std::time::Instant, tokio::time::Instant)>,
    forced: bool,
    diagnostic: diagnostic::Diagnostic,
    collected: Option<std::sync::mpsc::Sender<std::process::ExitStatus>>,
}

impl Process {
    #[must_use]
    pub fn observe_collection(&mut self) -> std::sync::mpsc::Receiver<std::process::ExitStatus> {
        let (send, receive) = std::sync::mpsc::channel();
        self.collected = Some(send);
        receive
    }

    /// # Errors
    /// Returns the failure of the step it delegates to.
    pub fn start(command: &mut Command) -> Result<Self, String> {
        Self::launch(command, Stdio::null())
    }
    /// # Errors
    /// Returns the failure of the step it delegates to.
    pub fn start_observed(command: &mut Command) -> Result<Self, String> {
        Self::launch(command, Stdio::piped())
    }

    fn launch(command: &mut Command, stderr: Stdio) -> Result<Self, String> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr)
            .spawn()
            .map_err(|_| "launch: cannot spawn owned process")?;
        let input = child.stdin.take();
        let diagnostic = diagnostic::Diagnostic::start(child.stderr.take());
        let Some(output) = child.stdout.take() else {
            drop(input);
            echo_lab_core::run_command::stop_child(
                &mut Reaped(&mut child),
                echo_lab_core::run_command::CLEANUP,
                false,
            )?;
            return Err("launch: missing owned stdout".into());
        };
        Ok(Self {
            child,
            input,
            output,
            pending: Vec::new(),
            status: None,
            stopping: None,
            forced: false,
            diagnostic,
            collected: None,
        })
    }

    pub fn id(&self) -> Option<u32> {
        self.child.id()
    }

    pub fn exit_summary(&self) -> String {
        self.status.map_or_else(
            || "unavailable".into(),
            |status| {
                format!(
                    "{status}; forced={}; diagnostic={}",
                    self.forced,
                    self.diagnostic.summary()
                )
            },
        )
    }

    /// # Errors
    /// Returns the failure of the step it delegates to.
    pub async fn line(&mut self) -> Result<Value, String> {
        line::read(&mut self.output, &mut self.pending).await
    }

    /// # Errors
    /// Returns the failure as text, such as `process: unexpected observation`.
    pub async fn expect(&mut self, event: &str) -> Result<Value, String> {
        let value = self.line().await?;
        if value["event"] != event {
            // A failing helper names its reason; the report carries it.
            return Err(match value["reason"].as_str() {
                Some(reason) => format!("process: unexpected observation ({}: {reason})", value["event"]),
                None => "process: unexpected observation".into(),
            });
        }
        Ok(value)
    }

    /// # Errors
    /// Returns the failure as text, such as `process: cannot encode control`; `process: control closed`.
    pub async fn send(&mut self, value: &Value) -> Result<(), String> {
        let mut bytes = serde_json::to_vec(value).map_err(|_| "process: cannot encode control")?;
        bytes.push(b'\n');
        let input = self.input.as_mut().ok_or("process: control closed")?;
        input
            .write_all(&bytes)
            .await
            .map_err(|_| "process: cannot write control")?;
        input.flush().await.map_err(|_| "process: cannot flush control".into())
    }

    /// # Errors
    /// Returns the failure as text, such as `cleanup: cannot kill owned child`; `cleanup: cannot reap owned child`.
    #[allow(clippy::disallowed_methods, reason = "Existing host time")]
    pub async fn close(&mut self) -> Result<(), String> {
        drop(self.input.take());
        let (_, deadline) = *self.stopping.get_or_insert_with(|| {
            (
                std::time::Instant::now(),
                tokio::time::Instant::now() + echo_lab_core::run_command::CLEANUP,
            )
        });
        if self.status.is_none() {
            let status = if self.forced {
                self.child.wait().await
            } else if let Ok(result) = tokio::time::timeout_at(deadline, self.child.wait()).await {
                result
            } else {
                self.child
                    .start_kill()
                    .map_err(|_| "cleanup: cannot kill owned child")?;
                self.forced = true;
                self.child.wait().await
            }
            .map_err(|_| "cleanup: cannot reap owned child")?;
            self.status = Some(status);
        }
        self.diagnostic.finish(deadline).await;
        if self.status.is_some_and(|status| status.success()) {
            Ok(())
        } else {
            Err("cleanup: owned child exited nonzero".into())
        }
    }

    /// # Errors
    /// Returns the failure as text, such as `process: cannot observe child exit`.
    pub fn exited(&mut self) -> Result<bool, String> {
        if self.status.is_none() {
            self.status = self
                .child
                .try_wait()
                .map_err(|_| "process: cannot observe child exit")?;
        }
        Ok(self.status.is_some())
    }
}

/// Tokio's child behind echo-lab-core's `ReapChild`: the orphan rule needs a local type (ADR 0057).
struct Reaped<'a>(&'a mut Child);

impl echo_lab_core::run_command::ReapChild for Reaped<'_> {
    fn exited(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        self.0.try_wait()
    }
    fn force(&mut self) -> std::io::Result<()> {
        self.0.start_kill()
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        drop(self.input.take());
        if self.status.is_none() {
            let remaining = self.stopping.map_or(echo_lab_core::run_command::CLEANUP, |start| {
                echo_lab_core::run_command::CLEANUP.saturating_sub(start.0.elapsed())
            });
            if let Ok((status, _)) =
                echo_lab_core::run_command::stop_child(&mut Reaped(&mut self.child), remaining, self.forced)
            {
                self.status = Some(status);
            }
        }
        if let Some(observer) = self.collected.take()
            && let Some(status) = self.status
        {
            let _ = observer.send(status);
        }
    }
}

#[must_use]
pub fn host(python: &str) -> Command {
    let mut command = Command::new(python);
    command
        .arg("-u")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../echo-lab/src/lab_run/sim/host.py"));
    command
}

/// Wall-clock liveness guards. In a sim run the bridge's time is its stepped clock, and every timing
/// verdict is taken on that clock or on event order. Host wall time only names a process, socket or
/// fake that stopped making progress, so these bounds are many times what a stage takes on a quiet
/// host: a loaded runner stretches every stage, and a slow stage is never a failure.
/// One wait on a real process, socket or local fake.
pub const STAGE_LIVENESS: std::time::Duration = std::time::Duration::from_secs(60);
/// A whole journey, stages and process starts included; the session drivers' run deadline.
pub const RUN_LIVENESS: std::time::Duration = std::time::Duration::from_secs(120);

// An announcement proves child-side readiness, not caller-side reachability.
// Share one budget with host observation.
const READINESS: std::time::Duration = std::time::Duration::from_secs(20);
// Bound each connection attempt while retaining the same overall admission deadline.
const PROBE: std::time::Duration = std::time::Duration::from_millis(250);

#[must_use]
pub fn readiness_deadline() -> tokio::time::Instant {
    tokio::time::Instant::now() + READINESS
}

pub async fn connect(address: std::net::SocketAddr) -> bool {
    tokio::net::TcpStream::connect(address).await.is_ok()
}

/// # Errors
/// Returns the failure as text, such as `launch: hassmic-host readiness timed out after 20000 ms`; `launch: missing host address`.
pub async fn admit_host<O, P, F>(
    endpoints: &mut Vec<std::net::SocketAddr>,
    observation: O,
    deadline: tokio::time::Instant,
    probe: P,
) -> Result<std::net::SocketAddr, String>
where
    O: std::future::Future<Output = Result<Value, String>>,
    P: FnMut(std::net::SocketAddr) -> F,
    F: std::future::Future<Output = bool>,
{
    let value = tokio::time::timeout_at(deadline, observation)
        .await
        .map_err(|_| "launch: hassmic-host readiness timed out after 20000 ms")??;
    let address = value["address"].as_str().ok_or("launch: missing host address")?;
    let address: std::net::SocketAddr = address.parse().map_err(|_| "launch: invalid host address")?;
    if address.ip() != std::net::Ipv4Addr::LOCALHOST || address.port() == 0 {
        return Err("launch: host must target 127.0.0.1".into());
    }
    admit(endpoints, address, deadline, probe).await?;
    Ok(address)
}

/// # Errors
/// Returns the failure of the step it delegates to.
pub async fn admit<P, F>(
    endpoints: &mut Vec<std::net::SocketAddr>,
    address: std::net::SocketAddr,
    deadline: tokio::time::Instant,
    mut probe: P,
) -> Result<(), String>
where
    P: FnMut(std::net::SocketAddr) -> F,
    F: std::future::Future<Output = bool>,
{
    let ready = async {
        while tokio::time::Instant::now() < deadline {
            if tokio::time::timeout(PROBE, probe(address)).await == Ok(true) && tokio::time::Instant::now() < deadline {
                return true;
            }
            // Retry only after a completed failed probe, yielding to the child
            // and cancellation instead of using a fixed sleep as readiness.
            tokio::task::yield_now().await;
        }
        false
    };
    if tokio::time::timeout_at(deadline, ready).await != Ok(true) {
        return Err(format!("launch: endpoint {address} readiness timed out after 20000 ms"));
    }
    endpoints.push(address);
    Ok(())
}

#[cfg(test)]
mod readiness_tests;
