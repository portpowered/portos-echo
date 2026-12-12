//! Observe bridge process creation from exec through teardown on Linux.
use super::super::process::Process;
use std::{
    collections::HashSet,
    fs::{File, Permissions},
    io::{BufRead, BufReader},
    os::unix::fs::PermissionsExt,
    path::Path,
};
use tokio::process::Command;

const INCOMPLETE: &str = "m2: incomplete bridge process trace";
const LOG: &str = "process.trace";

pub(super) struct ProcessTrace(tempfile::TempDir);

impl ProcessTrace {
    pub(super) fn command_for(binary: &Path) -> Result<(Command, Option<Self>), String> {
        let trace = Self::requested()?;
        let command = trace
            .as_ref()
            .map_or_else(|| Command::new(binary), |trace| trace.command(binary));
        Ok((command, trace))
    }

    fn requested() -> Result<Option<Self>, String> {
        match std::env::var("ECHO_LAB_M2_TRACE_PROCESS").as_deref() {
            Err(std::env::VarError::NotPresent) => Ok(None),
            Ok("1") => Self::new().map(Some),
            _ => Err("m2: ECHO_LAB_M2_TRACE_PROCESS must be unset or 1".into()),
        }
    }

    fn new() -> Result<Self, String> {
        tempfile::Builder::new()
            .prefix("echo-m2-process-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir()
            .map(Self)
            .map_err(|_| "m2: cannot create private process trace directory".into())
    }

    fn command(&self, binary: &Path) -> Command {
        let mut command = Command::new("strace");
        // Follow threads as well as children. Raw exec arguments keep paths and
        // environment contents out of the trace. Kill tracees if cleanup kills strace.
        command
            .args(["-f", "-z", "--kill-on-exit", "-e", "trace=process"])
            .args(["-e", "raw=execve,execveat", "-e", "signal=none", "-o"])
            .arg(self.0.path().join(LOG))
            .arg("--")
            .arg(binary);
        command
    }

    pub(super) fn count(&self, expected_exit: i32) -> Result<usize, String> {
        let trace = File::open(self.0.path().join(LOG)).map_err(|_| INCOMPLETE)?;
        count_processes(BufReader::new(trace), expected_exit).map_err(str::to_owned)
    }
}

pub(super) async fn close_bridge(
    bridge: Option<&mut Process>,
    trace: Option<ProcessTrace>,
    children: &mut Option<usize>,
) -> Result<(), String> {
    if let Some(bridge) = bridge {
        bridge.close().await?;
    }
    if let Some(trace) = trace {
        let count = trace.count(0)?;
        *children = Some(count);
        if count != 0 {
            return Err("m2: bridge created a child process".into());
        }
    }
    Ok(())
}

fn count_processes(trace: impl BufRead, expected_exit: i32) -> Result<usize, &'static str> {
    let mut lines = trace.lines();
    let first = lines.next().ok_or(INCOMPLETE)?.map_err(|_| INCOMPLETE)?;
    let (root, exec) = entry(&first)?;
    if !exec.starts_with("execve(") || !matches!(result(exec)?, "0" | "0x0") {
        return Err(INCOMPLETE);
    }
    let mut started = HashSet::from([root]);
    let mut observed = HashSet::from([root]);
    let mut exited = HashSet::new();
    let mut count = 0;
    let root_exit = format!("+++ exited with {expected_exit} +++");
    for line in lines {
        let line = line.map_err(|_| INCOMPLETE)?;
        let (pid, call) = entry(&line)?;
        observed.insert(pid);
        if call.starts_with("+++ ") {
            if !call.ends_with(" +++") || (pid == root && call != root_exit) || !exited.insert(pid) {
                return Err(INCOMPLETE);
            }
        } else if let Some((child, thread)) = creation(call)? {
            if !started.insert(child) {
                return Err(INCOMPLETE);
            }
            count += usize::from(!thread);
        }
    }
    if started != exited || observed != exited {
        return Err(INCOMPLETE);
    }
    Ok(count)
}

fn entry(line: &str) -> Result<(u32, &str), &'static str> {
    let (pid, call) = line.trim().split_once(char::is_whitespace).ok_or(INCOMPLETE)?;
    Ok((pid.parse().map_err(|_| INCOMPLETE)?, call.trim_start()))
}

fn result(call: &str) -> Result<&str, &'static str> {
    call.rsplit_once(" = ")
        .map(|(_, result)| result.trim())
        .ok_or(INCOMPLETE)
}

fn creation(call: &str) -> Result<Option<(u32, bool)>, &'static str> {
    let Some((name, args)) = call.split_once('(') else {
        return Err(INCOMPLETE);
    };
    let thread = match name {
        "fork" | "vfork" => false,
        "clone" | "clone3" => args
            .split_once("flags=")
            .and_then(|(_, flags)| flags.split([',', '}', ')']).next())
            .ok_or(INCOMPLETE)?
            .split('|')
            .any(|flag| flag == "CLONE_THREAD"),
        _ => return Ok(None),
    };
    let child = result(call)?.parse().map_err(|_| INCOMPLETE)?;
    Ok(Some((child, thread)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "T3 process witness requires Linux strace"]
    async fn t3_m2_process_observer_counts_a_short_lived_child() {
        let trace = ProcessTrace::new().unwrap();
        let status = trace
            .command(Path::new("/bin/sh"))
            .args(["-c", "/bin/true & wait $!"])
            .status()
            .await
            .unwrap();
        assert!(status.success());
        assert_eq!(trace.count(0), Ok(1));
    }

    #[test]
    fn count_requires_exec_and_exit_for_every_followed_task() {
        let start = "10 execve(0x1, 0x2, 0x3) = 0\n";
        let thread = "10 clone3({flags=CLONE_VM|CLONE_THREAD, exit_signal=0}, 88) = 11\n";
        let root_exit = "10 +++ exited with 0 +++\n";
        let thread_exit = "11 +++ exited with 0 +++\n";
        let complete = format!("{start}{thread}{root_exit}{thread_exit}");
        assert_eq!(count_processes(complete.as_bytes(), 0), Ok(0));
        assert_eq!(count_processes(complete.as_bytes(), 1), Err(INCOMPLETE));
        let missing_exit = format!("{start}{thread}{root_exit}");
        assert_eq!(count_processes(missing_exit.as_bytes(), 0), Err(INCOMPLETE));
        assert_eq!(count_processes(root_exit.as_bytes(), 0), Err(INCOMPLETE));
    }
}
