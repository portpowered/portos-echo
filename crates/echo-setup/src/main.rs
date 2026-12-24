use echo_setup::{
    Failure, Result,
    cli::{self, output},
};
use std::io::{self, Write};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    std::process::exit(Box::pin(run()).await);
}

async fn run() -> i32 {
    let mut args = std::env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == "wifi") {
        return echo_setup::wifi::run(args.skip(1))
            .await
            .unwrap_or_else(|_| invalid_usage());
    }
    if args.peek().is_some_and(|arg| arg == "connection") {
        return Box::pin(echo_setup::connection::run(args.skip(1)))
            .await
            .unwrap_or_else(|_| invalid_usage());
    }
    let Ok(options) = cli::Options::parse(args) else {
        return invalid_usage();
    };
    if options.command == "--help" {
        let _ = write!(io::stdout(), "{}", cli::HELP);
        return 0;
    }
    if options.command == "--version" {
        let _ = writeln!(io::stdout(), "echo-setup {}", cli::VERSION);
        return 0;
    }
    let cancelled = echo_setup::Cancellation::default();
    let signal = cancelled.clone();
    let interrupt = matches!(options.command.as_str(), "install" | "update").then(|| {
        tokio::spawn(async move {
            let _ = tokio::signal::ctrl_c().await;
            signal.cancel();
        })
    });
    let result: Result<serde_json::Value> = match options.command.as_str() {
        "install" | "update" => echo_setup::install::install(
            &options,
            |prompt| present(&options, prompt),
            || {
                instruct(
                    &options,
                    "Say Computer, pause, then ask a question near the Echo. Waiting for a played reply.",
                )
            },
            |message| instruct(&options, message),
            &cancelled,
        )
        .await
        .map(|version| output::installed(&options.command, &version)),
        "status" | "uninstall" | "rollback" => echo_setup::lifecycle::execute(&options).await,
        "doctor" => Ok(echo_setup::doctor::execute(&options).await),
        _ => Err(Failure("command_not_implemented")),
    };
    if let Some(interrupt) = interrupt {
        interrupt.abort();
    }
    let event = output::terminal_event(&options.command, result);
    render(&options, &event);
    output::exit_code(&event)
}

fn invalid_usage() -> i32 {
    let _ = writeln!(io::stderr(), "echo-setup: invalid usage; see --help");
    2
}

fn present(options: &cli::Options, prompt: &echo_setup::setup::Prompt) -> Result<()> {
    let event = serde_json::to_value(prompt).map_err(|_| Failure("output_failed"))?;
    let mut output = io::stdout().lock();
    if options.json {
        writeln!(output, "{event}")
    } else {
        writeln!(
            output,
            "{}: visit {} and enter {}.",
            event["provider"].as_str().unwrap_or("account"),
            event["verification_uri"].as_str().unwrap_or(""),
            event["user_code"].as_str().unwrap_or("")
        )
    }
    .and_then(|()| output.flush())
    .map_err(|_| Failure("output_failed"))
}

fn instruct(options: &cli::Options, message: &str) -> Result<()> {
    let mut output = io::stdout().lock();
    if options.json {
        let event = serde_json::json!({"type":"instruction", "message":message});
        writeln!(output, "{event}")
    } else {
        writeln!(output, "{message}")
    }
    .and_then(|()| output.flush())
    .map_err(|_| Failure("output_failed"))
}

fn render(options: &cli::Options, event: &serde_json::Value) {
    if options.json {
        let _ = writeln!(io::stdout(), "{event}");
    } else {
        match options.command.as_str() {
            "install" | "update" if event["ok"] == true => {
                let version = event["version"].as_str().unwrap_or("unavailable");
                let _ = writeln!(
                    io::stdout(),
                    "Echo {version} installed, linked and confirmed a fresh wake and played reply."
                );
            }
            "status" if event.get("process").is_some() => {
                let _ = writeln!(io::stdout(), "{event}");
            }
            "doctor" => {
                if let Some(checks) = event["checks"].as_array() {
                    for check in checks {
                        let name = check["name"].as_str().unwrap_or("unavailable");
                        let state = if check["warned"] == true {
                            "WARN"
                        } else if check["ok"] == true {
                            "OK"
                        } else if check["timed_out"] == true {
                            "TIMEOUT"
                        } else {
                            "FAIL"
                        };
                        let fix = check["fix"].as_str().unwrap_or("");
                        // The camera check says what it measured: sizes and timings only.
                        let detail = check["detail"]
                            .as_str()
                            .map_or_else(String::new, |detail| format!("({detail}) "));
                        let _ = writeln!(io::stdout(), "{name}: {state} {detail}{fix}");
                    }
                }
                let mode = event["auth_mode"].as_str().unwrap_or("unavailable");
                let _ = writeln!(io::stdout(), "auth_mode: {mode}");
            }
            "rollback" if event["ok"] == true => {
                let _ = writeln!(io::stdout(), "Echo rolled back and started.");
            }
            "uninstall" if event["ok"] == true => {
                let state = if options.purge { "purged" } else { "state retained" };
                let _ = writeln!(io::stdout(), "Echo uninstalled ({state}).");
            }
            _ => {
                let error = event["error"].as_str().unwrap_or("device_operation_failed");
                let _ = writeln!(io::stderr(), "{}", output::error_line(error));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn terminal_exit_distinguishes_bounded_setup_timeout() {
        for (ok, error, code) in [
            (true, "", 0),
            (false, "setup_timeout", 3),
            (false, "setup_voice_unready", 3),
            (false, "setup_wake_unheard", 3),
            (false, "update_config_requires_force", 1),
            (false, "install_config_requires_force", 1),
            (false, "setup_call_start_failed", 3),
            (false, "setup_wake_dropped", 3),
            (false, "setup_chatgpt_timeout", 3),
            (false, "setup_portos_timeout", 3),
            (false, "setup_chatgpt_code_expired", 3),
            (false, "setup_portos_code_expired", 3),
            (false, "setup_account_unsettled", 1),
            (false, "setup_cancelled", 1),
            (false, "setup_account_cancelled", 1),
            (false, "setup_wifi_required", 1),
            (false, "setup_carry_failed", 1),
        ] {
            assert_eq!(
                super::output::exit_code(&serde_json::json!({"ok":ok,"error":error})),
                code
            );
        }
    }

    #[test]
    fn wake_stage_failures_use_fixed_text_and_json_at_exit_three() {
        use super::{Failure, output};
        for (error, fix) in [
            (
                "setup_call_start_failed",
                "Call startup failed after the fresh wake (call.start_failed). Run doctor and retry setup.",
            ),
            (
                "setup_wake_dropped",
                "The fresh wake was dropped before a reply (wake.dropped). Run doctor and retry setup.",
            ),
        ] {
            let event = output::terminal_event("install", Err(Failure(error)));
            assert_eq!(
                event,
                serde_json::json!({
                    "type":"result", "command":"install", "ok":false, "error":error, "fix":fix
                })
            );
            assert_eq!(output::exit_code(&event), 3);
            assert_eq!(output::error_line(error), format!("echo-setup: {error}. {fix}"));
        }
    }
}
