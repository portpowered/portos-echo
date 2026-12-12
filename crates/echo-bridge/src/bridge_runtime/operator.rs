//! The operator commands the binary runs once they are parsed and prepared offline
//! (`echo_bridge_host::bridge_operator`): the kill switch, the account commands with
//! the screen's sign-in, and `codex tools --json`.
use crate::{
    Error,
    bridge_operator::{
        Prepared,
        codex_host::{self, ACCOUNT_TIMEOUT, account_error},
    },
    bridge_runtime::bridge_screen::Screen,
};
use echo_config::LiveMode;
use echo_screen_contract::UiState;
use echo_signin::{
    OperatorCommand,
    signin_codex::{self, AccountError},
};
use std::io::Write;
use tokio::time::Instant;

mod declarations;

#[cfg(test)]
type ScreenObserver = tokio::sync::oneshot::Sender<(
    std::net::SocketAddr,
    tokio::sync::mpsc::Receiver<echo_screen_contract::UiAction>,
)>;

/// Write the default Echo model-facing declarations as one JSON array.
/// # Errors
/// Reject invalid grammar before startup.
pub fn codex_tools(args: impl IntoIterator<Item = std::ffi::OsString>, out: &mut impl Write) -> Result<(), Error> {
    if !args.into_iter().eq(["tools", "--json"]) {
        return Err(Error::Input);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Error::Unavailable)?;
    let declarations = runtime.block_on(declarations::declarations(declarations::Switches::Echo))?;
    serde_json::to_writer(&mut *out, &declarations).map_err(|_| Error::Control)?;
    writeln!(out).map_err(|_| Error::Control)
}

/// Execute with an owned generation and awaited generation and screen cleanup.
/// # Errors
/// Fixed configuration, account, output or cleanup diagnostics.
pub async fn execute(command: Prepared, writer: &mut impl Write) -> Result<(), Error> {
    execute_controlled(command, writer, std::future::pending()).await
}

/// Cancellation drops the account future, then awaits cleanup before releasing ownership.
/// # Errors
/// Cancellation is a control error; cleanup failures remain visible.
pub async fn execute_controlled(
    command: Prepared,
    writer: &mut impl Write,
    cancelled: impl std::future::Future<Output = ()>,
) -> Result<(), Error> {
    let (config, operation) = command.into_parts();
    if let OperatorCommand::KillSwitch { enabled } = operation {
        echo_bridge_core::bridge_kill::mutate(&config.audit.log_dir.join("bridge-kill"), enabled)?;
        let label = if enabled { "on" } else { "off" };
        return writeln!(writer, "kill-switch: {label}")
            .and_then(|()| writer.flush())
            .map_err(|_| Error::Control);
    }
    if matches!(operation, OperatorCommand::Signin { .. }) && config.live.mode != LiveMode::Chatgpt {
        return Err(Error::Authorization);
    }
    let live = &config.live;
    let supervisor = codex_host::routed_supervisor(
        &config.codex,
        live.mode,
        Some(&live.credential_file),
        None,
        crate::bridge_voice::launch(),
    )?;
    execute_with_supervisor(
        (config, operation),
        supervisor,
        writer,
        cancelled,
        #[cfg(test)]
        None,
    )
    .await
}

async fn execute_with_supervisor(
    (config, operation): (echo_config::BridgeConfig, OperatorCommand),
    supervisor: echo_codex::codex_supervisor::Supervisor,
    writer: &mut impl Write,
    cancelled: impl std::future::Future<Output = ()>,
    #[cfg(test)] release: Option<ScreenObserver>,
) -> Result<(), Error> {
    let mut screen =
        Screen::bind(matches!(operation, OperatorCommand::Signin { .. }).then_some(&config.screen)).await?;
    #[cfg(test)]
    if let Some(release) = release {
        let address = screen.address().ok_or(Error::Screen)?;
        let _ = release.send((address, screen.release_observer()));
    }
    let deadline = Instant::now() + ACCOUNT_TIMEOUT;
    let mut terminal_published = false;
    let result = codex_host::run(supervisor, cancelled, deadline, async |supervisor| {
        let result = signin_codex::execute(
            supervisor.io().map_err(codex_host::process_error)?,
            config.live.mode,
            operation,
            writer,
            |prompt| {
                screen
                    .publish(UiState::Ready {
                        message: prompt.message(),
                    })
                    .map_err(|_| AccountError::Output)
            },
            deadline,
        )
        .await;
        if result.is_err() {
            screen
                .publish_confirmed(UiState::Error {
                    message: "Run echo-bridge signin with your config, then restart the bridge.".into(),
                    relink: true,
                })
                .await?;
            terminal_published = true;
        }
        result.map_err(account_error)
    })
    .await;
    // Confirmation queues the Error. The HTTP connection still needs to drain it.
    let screen = if terminal_published {
        screen.close_gracefully().await.map(|_| ())
    } else {
        screen.close().await
    };
    screen.and(result)
}

#[cfg(test)]
#[path = "operator/signin_tests.rs"]
mod tests;
