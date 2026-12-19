use echo_bridge::{
    Error, bridge_input, bridge_mcp, bridge_operator, bridge_runtime, bridge_state, bridge_time::clock_command,
};
use std::{ffi::OsString, io::Write, process::ExitCode};

use echo_bridge_install::{boot, exec_role, install, screen_apk};

fn main() -> ExitCode {
    // The exec role's server re-executes this binary for its helpers.
    echo_codex_embed::helpers(&std::env::args_os().collect::<Vec<_>>());
    let mut args = std::env::args_os();
    if args.next().is_some_and(|program| echo_device::satellite_name(&program)) {
        return device(args);
    }
    let mut args = args.peekable();
    match args.peek().and_then(|arg| arg.to_str()) {
        Some("device") => return device(args.skip(1)),
        Some("boot") => return boot::dispatch(args.skip(1)),
        Some("state") => return state(args.skip(1)),
        Some("import-muse") => return import_muse(args.skip(1)),
        Some("install") => return install::dispatch(args.skip(1)),
        Some("exec") => return exec_role::dispatch(args.skip(1)),
        #[cfg(any(target_os = "android", target_os = "linux"))]
        Some("__boot-launch") if cfg!(target_os = "android") => return boot::launch(args.skip(1), clock_sync),
        Some("wifi") => return ExitCode::from(echo_bridge::device_wifi::usb_command(args.skip(1))),
        Some("--version") => {
            if args.nth(1).is_some() {
                return input_error(&Error::Input);
            }
            return outcome(
                screen_apk::version(std::io::stdout().lock(), env!("CARGO_PKG_VERSION")).map_err(|_| Error::Control),
            );
        }
        Some("codex") => {
            return outcome(bridge_runtime::operator::codex_tools(
                args.skip(1),
                &mut std::io::stdout(),
            ));
        }
        Some("notices") => {
            if args.nth(1).is_some() {
                return input_error(&Error::Input);
            }
            return outcome(bridge_operator::notices(&mut std::io::stdout()));
        }
        _ => (),
    }
    match args.map(OsString::into_string).collect::<Result<Vec<_>, _>>() {
        Ok(args) => bridge(&args),
        Err(_) => input_error(&Error::Input),
    }
}

// The boot launcher's clock role: `clock sync`, as the operator command runs it.
#[cfg(any(target_os = "android", target_os = "linux"))]
fn clock_sync() -> Result<(), &'static str> {
    let args = ["clock".to_owned(), "sync".to_owned()];
    let command = clock_command::parse(&args)
        .map_err(|_| "prepare clock sync")?
        .ok_or("prepare clock sync")?;
    command.execute(&mut std::io::stdout()).map_err(|_| "clock sync failed")
}

fn device(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    // Boot's device role dies with the supervisor that started it.
    #[cfg(any(target_os = "android", target_os = "linux"))]
    if let Err(stage) = boot::guard_device_role() {
        let _ = writeln!(std::io::stderr(), "echo-bridge device: {stage}");
        return ExitCode::from(2);
    }
    match echo_device::run_with_wifi(args, echo_bridge::device_wifi::HANDLER) {
        Ok(never) => match never {},
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "echo-bridge device: {error}");
            ExitCode::from(2)
        }
    }
}

fn bridge(args: &[String]) -> ExitCode {
    match bridge_mcp::parse(args) {
        Ok(Some(command)) => return mcp_operator(command),
        Err(error) => return input_error(&error),
        Ok(None) => (),
    }
    match clock_command::parse(args) {
        Ok(Some(command)) => return outcome(command.execute(&mut std::io::stdout())),
        Err(error) => return input_error(&error),
        Ok(None) => (),
    }
    match bridge_operator::parse(args) {
        Ok(Some(command)) => return operator(command),
        Err(error) => return input_error(&error),
        Ok(None) => (),
    }
    // Repair broken config or settings from last-good before they are read.
    if let Err(error) = boot_state(args) {
        return input_error(&error);
    }
    let settings = match bridge_input::parse(args) {
        Ok(Some(settings)) => settings,
        Ok(None) => {
            return outcome(writeln!(std::io::stdout(), "{}", bridge_operator::HELP).map_err(|_| Error::Control));
        }
        Err(error) => {
            return input_error(&error);
        }
    };
    if let Some(config) = &settings.config
        && let Err(error) = bridge_operator::prepare_codex_env(&config.codex)
    {
        return input_error(&error);
    }
    if let Some(startup) = &settings.startup {
        for warning in startup.deprecations.iter().chain(startup.warning.iter()) {
            let _ = writeln!(std::io::stderr(), "echo-bridge: {warning}");
        }
    }
    if settings.sim_clock {
        return outcome(bridge_runtime::bridge_clock::execute(settings));
    }
    outcome(echo_bridge::bridge_voice::execute_process(settings))
}

/// Take the run lock, choose embedded Codex's trust and `CODEX_HOME`, then repair
/// the config and settings overlay from last-good. A successful exec in between
/// releases this image's lock and the final image performs the repair.
fn boot_state(args: &[String]) -> Result<(), Error> {
    let Some(locked) = bridge_state::lock(args) else {
        return Ok(());
    };
    if let Some(codex) = locked.codex() {
        bridge_operator::prepare_codex_env(codex)?;
    }
    locked.reconcile(args);
    Ok(())
}

fn state(args: impl Iterator<Item = OsString>) -> ExitCode {
    let command = args
        .map(OsString::into_string)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| Error::Input)
        .and_then(|args| bridge_state::parse(&args));
    match command {
        Ok(command) => outcome(command.execute(&mut std::io::stdout())),
        Err(error) => input_error(&error),
    }
}

fn import_muse(args: impl Iterator<Item = OsString>) -> ExitCode {
    let command = args
        .map(OsString::into_string)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| Error::Input)
        .and_then(|args| bridge_operator::ImportMuse::parse(&args));
    match command {
        Ok(command) => outcome(command.execute(&mut std::io::stdout())),
        Err(error) => input_error(&error),
    }
}

fn mcp_operator(command: bridge_mcp::Command) -> ExitCode {
    let command = match command.prepare() {
        Ok(command) => command,
        Err(error) => return input_error(&error),
    };
    outcome(
        bridge_runtime::owner_runtime().and_then(|runtime| runtime.block_on(command.execute(&mut std::io::stdout()))),
    )
}

fn operator(command: bridge_operator::Command) -> ExitCode {
    let operation = match command.prepare() {
        Ok(prepared) => prepared,
        Err(error) => return input_error(&error),
    };
    if let Err(error) = operation.prepare_process_env() {
        return input_error(&error);
    }
    for warning in operation.warnings() {
        let _ = writeln!(std::io::stderr(), "echo-bridge: {warning}");
    }
    outcome(
        bridge_runtime::owner_runtime()
            .and_then(|runtime| runtime.block_on(bridge_runtime::operator::execute(operation, &mut std::io::stdout()))),
    )
}

fn input_error(error: &Error) -> ExitCode {
    let _ = writeln!(std::io::stderr(), "echo-bridge: {error}");
    ExitCode::from(2)
}

fn outcome(result: Result<(), Error>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "echo-bridge: {error}");
            match error {
                Error::Prompt(_)
                | Error::PromptConfig(_)
                | Error::Input
                | Error::CodexHomeRequired
                | Error::CodexHome
                | Error::CodexCaFile
                | Error::CodexImport
                | Error::State(_) => ExitCode::from(2),
                _ => ExitCode::FAILURE,
            }
        }
    }
}
