//! Single stdout owner; stderr is drained independently before any wait.
use super::*;
use tokio::process::{Child, ChildStdin, ChildStdout};

#[path = "diagnostics.rs"]
mod diagnostics;

const AWAITING_SIGNIN: &str = r#"{"event":"bridge.awaiting_signin"}"#;

pub(super) struct Process {
    name: &'static str,
    expected: String,
    pub(super) child: Child,
    capture: std::sync::Arc<diagnostics::Capture>,
    stderr_task: Option<tokio::task::JoinHandle<()>>,
    trace: Option<PathBuf>,
    port: Option<u16>,
    host_capture: Option<std::sync::Arc<diagnostics::Capture>>,
    pub(super) input: Option<ChildStdin>,
    pub(super) lines: Lines<BufReader<ChildStdout>>,
}

impl Process {
    pub(super) fn spawn(command: &mut Command) -> Self {
        let name = if Path::new(command.as_std().get_program())
            .file_stem()
            .is_some_and(|name| name == "echo-bridge")
        {
            "echo-bridge"
        } else {
            "host controller"
        };
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(name == "echo-bridge")
            .spawn()
            .unwrap();
        let input = child.stdin.take();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let (capture, stderr_task) = diagnostics::drain(child.stderr.take().unwrap());
        let expected = if name == "echo-bridge" {
            "bridge.ready"
        } else {
            "host port"
        }
        .into();
        Self {
            name,
            expected,
            child,
            capture,
            stderr_task: Some(stderr_task),
            trace: None,
            port: None,
            host_capture: None,
            input,
            lines,
        }
    }
    pub(super) fn with_host(mut self, port: u16, trace: PathBuf) -> Self {
        self.port = Some(port);
        self.host_capture = diagnostics::Capture::host(port);
        self.trace = Some(trace);
        self
    }
    pub(super) async fn line(&mut self) -> String {
        let result = self.observe(OBSERVATION_TIMEOUT).await;
        assert!(result.is_ok(), "{}", result.as_ref().err().unwrap());
        result.unwrap()
    }
    async fn observe(&mut self, deadline: Duration) -> Result<String, String> {
        let (name, lines) = (self.name, &mut self.lines);
        let response = tokio::time::timeout(deadline, async {
            loop {
                let line = lines.next_line().await;
                // Boot supervision's receipt for a signed-out wait is never a reply.
                if !matches!(&line, Ok(Some(line)) if name == "echo-bridge" && line == AWAITING_SIGNIN) {
                    break line;
                }
            }
        })
        .await;
        let failure = match response {
            Ok(Ok(Some(line))) => {
                if self.name == "host controller"
                    && self.expected == "host port"
                    && let Ok(port) = line.trim().parse()
                {
                    self.capture.register(port);
                }
                if self.name == "echo-bridge" {
                    self.expected = "bridge.run_completed".into();
                }
                return Ok(line);
            }
            Err(_) => "timed out",
            Ok(Ok(None)) => "EOF before response",
            Ok(Err(_)) => "stdout read failed",
        };
        let snapshot = diagnostics::snapshot(self).await;
        let failure = if failure == "timed out" {
            format!("timed out after {deadline:?}")
        } else {
            failure.into()
        };
        Err(format!(
            "{} pid {:?}: {} waiting for {}\n{}",
            self.name,
            self.child.id(),
            failure,
            self.expected,
            snapshot
        ))
    }
    pub(super) async fn command(&mut self, command: &str) -> String {
        self.expected = format!("host command reply: {command}");
        self.input
            .as_mut()
            .unwrap()
            .write_all(format!("{command}\n").as_bytes())
            .await
            .unwrap();
        self.input.as_mut().unwrap().flush().await.unwrap();
        self.line().await
    }
    pub(super) async fn finish(&mut self, code: i32) {
        drop(self.input.take());
        self.collect(code).await;
    }
    // The child owns both health and screen listeners. Observe this child,
    // never whoever happens to bind its former ephemeral addresses.
    pub(super) fn assert_collected(&mut self) {
        assert!(
            self.child.try_wait().unwrap().is_some(),
            "{} listener owner still running",
            self.name
        );
    }
    pub(super) async fn collect(&mut self, code: i32) {
        let completion = tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await;
        let completion = match completion {
            Ok(status) => Ok(status),
            Err(_) => {
                let threads = self.child.id().map_or_else(String::new, threads);
                self.child.kill().await.unwrap();
                self.child.wait().await.unwrap();
                let error = self.stderr().await;
                Err(format!(
                    "{} listener owner did not complete within 5 s; threads (comm:state:wchan): {threads}; stderr: {}",
                    self.name,
                    diagnostics::safe(error.as_bytes())
                ))
            }
        };
        let status = completion.unwrap().unwrap();
        let error = self.stderr().await;
        assert_eq!(status.code(), Some(code), "{}", diagnostics::safe(error.as_bytes()));
    }
    pub(super) async fn stderr(&mut self) -> String {
        if let Some(mut task) = self.stderr_task.take() {
            let drained = tokio::time::timeout(Duration::from_secs(1), &mut task).await;
            if drained.is_err() {
                task.abort();
            }
            drained.unwrap().unwrap();
        }
        self.capture.raw()
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Some(task) = self.stderr_task.take() {
            task.abort();
        }
    }
}

// Where a child that missed its exit deadline waits, counted per distinct
// thread name, scheduler state and kernel wait channel (Linux /proc only).
fn threads(pid: u32) -> String {
    let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
        return "unavailable".into();
    };
    let mut counts = std::collections::BTreeMap::<String, usize>::new();
    for task in tasks.flatten() {
        let read = |name: &str| std::fs::read_to_string(task.path().join(name)).unwrap_or_default();
        let stat = read("stat");
        let state = stat
            .rsplit_once(") ")
            .and_then(|(_, rest)| rest.split(' ').next())
            .unwrap_or("?")
            .to_owned();
        *counts
            .entry(format!("{}:{state}:{}", read("comm").trim(), read("wchan").trim()))
            .or_default() += 1;
    }
    let threads: Vec<_> = counts
        .into_iter()
        .map(|(thread, count)| format!("{count}x {thread}"))
        .collect();
    threads.join(", ")
}

#[path = "observer_tests.rs"]
mod observer_tests;

#[path = "startup_tests.rs"]
mod startup_tests;
