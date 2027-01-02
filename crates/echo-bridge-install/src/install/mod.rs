use std::{
    ffi::OsString,
    io::{Read, Write},
    path::PathBuf,
    process::ExitCode,
};

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
mod android;
#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
mod files;
#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
mod host;
#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
pub(crate) mod ota;
#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
mod payload;
#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
mod policy;
#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests;
#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
mod transaction;
#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
mod volume;
#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
mod wake;

const USAGE: &str = "\
Usage: echo-bridge install --magiskpolicy ABSOLUTE_PATH [--stage ABSOLUTE_PATH] [--no-reboot] [--untested-board]
       echo-bridge install --update --stage ABSOLUTE_PATH [--no-reboot]
       echo-bridge install --repair --stage ABSOLUTE_PATH --host-stage --no-reboot
       echo-bridge install --rollback [--no-reboot]
       echo-bridge install --uninstall [--purge] [--no-reboot]
       echo-bridge install --sha256 < FILE";

struct Install {
    magiskpolicy: PathBuf,
    stage: Option<PathBuf>,
    reboot: bool,
    host_stage: bool,
    /// `--untested-board`: install on a model docs/devices.md lists as untested.
    untested_board: bool,
}

enum Request<'a> {
    Activate(Install),
    Repair(&'a str),
    Lifecycle(Action<'a>, bool),
}

#[derive(Clone, Copy)]
enum Action<'a> {
    Update(&'a str),
    Rollback,
    Uninstall {
        purge: bool,
    },
    #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
    FinishRetirement,
}

pub fn dispatch(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args: Vec<_> = args.into_iter().collect();
    if let [flag] = args.as_slice()
        && flag == "--sha256"
    {
        return report(
            sha256(std::io::stdin().lock(), std::io::stdout().lock()),
            std::io::stderr(),
        );
    }
    #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
    if let Some((head, tail)) = args.split_first()
        && (head == "--host" || head == "--host-child")
    {
        return report(host::dispatch(head == "--host-child", tail), std::io::stderr());
    }
    #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
    if args.first().is_some_and(|arg| arg == "--receive-stage") {
        return report(host::dispatch(false, &args), std::io::stderr());
    }
    if let [help] = args.as_slice()
        && (help == "--help" || help == "-h")
    {
        return if writeln!(std::io::stdout(), "{USAGE}").is_ok() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    let Some(request) = parse(&args) else {
        let _ = writeln!(std::io::stderr(), "{USAGE}");
        return ExitCode::from(2);
    };
    report_install(execute(request), std::io::stdout(), std::io::stderr())
}

fn report_install(result: echo_boot::Result<String>, mut stdout: impl Write, stderr: impl Write) -> ExitCode {
    report(
        result
            .and_then(|outcome| writeln!(stdout, "echo-bridge install: {outcome}").map_err(|_| "write install result")),
        stderr,
    )
}

/// Android 7.1 has no `sha256sum`, so A2's device scripts hash with this
/// binary there. The line is the one `sha256sum` prints for stdin.
fn sha256(mut input: impl Read, mut output: impl Write) -> echo_boot::Result<()> {
    use sha2::{Digest as _, Sha256};
    let mut hasher = Sha256::new();
    let mut buffer = [0; 8192];
    loop {
        let read = match input.read(&mut buffer) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            read => read.map_err(|_| "read hash input")?,
        };
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    writeln!(output, "{}  -", hex::encode(hasher.finalize())).map_err(|_| "write hash")
}

fn report(result: echo_boot::Result<()>, mut stderr: impl Write) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            let _ = writeln!(stderr, "echo-bridge install: {failure}");
            ExitCode::FAILURE
        }
    }
}

fn parse(args: &[OsString]) -> Option<Request<'_>> {
    let mut args = args.iter();
    let mut magiskpolicy = None;
    let mut stage = None;
    let mut action = None;
    let mut purge = false;
    let mut reboot = true;
    let mut host_stage = false;
    let mut untested_board = false;
    while let Some(argument) = args.next() {
        let slot = match argument.to_str()? {
            "--magiskpolicy" if magiskpolicy.is_none() => &mut magiskpolicy,
            "--stage" if stage.is_none() => &mut stage,
            flag @ ("--update" | "--rollback" | "--uninstall" | "--repair") if action.is_none() => {
                action = Some(flag);
                continue;
            }
            "--purge" if !purge => {
                purge = true;
                continue;
            }
            "--no-reboot" if reboot => {
                reboot = false;
                continue;
            }
            "--host-stage" if !host_stage => {
                host_stage = true;
                continue;
            }
            "--untested-board" if !untested_board => {
                untested_board = true;
                continue;
            }
            _ => return None,
        };
        let path = args.next()?.to_str()?;
        if !absolute_path(path) {
            return None;
        }
        *slot = Some(path);
    }
    // Only a fresh install opts in: the others act on an install that already did.
    match (
        request(action, magiskpolicy, stage, purge, reboot, host_stage)?,
        untested_board,
    ) {
        (request, false) => Some(request),
        (Request::Activate(install), true) => Some(Request::Activate(Install {
            untested_board: true,
            ..install
        })),
        _ => None,
    }
}

fn request<'a>(
    action: Option<&str>,
    magiskpolicy: Option<&str>,
    stage: Option<&'a str>,
    purge: bool,
    reboot: bool,
    host_stage: bool,
) -> Option<Request<'a>> {
    if host_stage && (!matches!(action, None | Some("--repair")) || stage.is_none() || reboot) {
        return None;
    }
    match (action, magiskpolicy, stage, purge) {
        (Some("--repair"), None, Some(stage), false) if host_stage => Some(Request::Repair(stage)),
        (None, Some(tool), stage, false) => Some(Request::Activate(Install {
            magiskpolicy: PathBuf::from(tool),
            stage: stage.map(PathBuf::from),
            reboot,
            host_stage,
            untested_board: false,
        })),
        (Some("--update"), None, Some(stage), false) => Some(Request::Lifecycle(Action::Update(stage), reboot)),
        (Some("--rollback"), None, None, false) => Some(Request::Lifecycle(Action::Rollback, reboot)),
        (Some("--uninstall"), None, None, purge) => Some(Request::Lifecycle(Action::Uninstall { purge }, reboot)),
        _ => None,
    }
}

fn absolute_path(path: &str) -> bool {
    path.strip_prefix('/').is_some_and(|parts| {
        parts.split('/').all(|part| {
            !part.is_empty()
                && !matches!(part, "." | "..")
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        })
    })
}

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
fn execute(request: Request<'_>) -> echo_boot::Result<String> {
    android::run(request)
}

#[cfg(not(any(target_os = "android", all(test, target_os = "linux"))))]
fn execute(request: Request<'_>) -> echo_boot::Result<String> {
    match request {
        Request::Activate(install) => drop((
            install.magiskpolicy,
            install.stage,
            install.reboot,
            install.host_stage,
            install.untested_board,
        )),
        Request::Repair(stage) => {
            let _ = stage;
        }
        Request::Lifecycle(Action::Update(stage), reboot) => {
            let _ = (stage, reboot);
        }
        Request::Lifecycle(Action::Uninstall { purge }, reboot) => {
            let _ = (purge, reboot);
        }
        Request::Lifecycle(Action::Rollback, _) => (),
    }
    Err("requires Android root")
}

#[cfg(test)]
mod sha256_tests {
    #[test]
    fn sha256_prints_the_sha256sum_line_for_stdin() {
        for (input, digest) in [
            (
                &b""[..],
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
            (
                b"abc",
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
        ] {
            let mut output = Vec::new();
            assert_eq!(super::sha256(input, &mut output), Ok(()));
            assert_eq!(output, format!("{digest}  -\n").into_bytes());
        }
    }

    #[test]
    fn sha256_takes_no_operands() {
        let args = ["--sha256", "/data/local/file"].map(std::ffi::OsString::from);
        assert!(super::parse(&args).is_none());
    }
}
