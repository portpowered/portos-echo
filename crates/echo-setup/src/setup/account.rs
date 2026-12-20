//! Private account dispatch. The bridge remains the only account/grant owner.
use super::wake::bounded;
use crate::{Failure, Result, adb::Adb};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use tokio::time::Instant;

/// A cancelled or ambiguous command cannot authorize another account owner.
/// Only the authored stop operation may establish a stopped remote boundary.
/// `cancelled` remembers that Ctrl+C interrupted a command in flight, so the
/// caller keeps the park that settled it (ADR 0041).
#[derive(Default)]
pub(super) struct AccountOwner {
    state: AtomicU8,
    cancelled: AtomicBool,
}

const IDLE: u8 = 0;
const ACTIVE: u8 = 1;
const UNSETTLED: u8 = 2;

struct Attempt<'a>(Option<&'a AtomicU8>);

impl Attempt<'_> {
    fn complete(mut self) {
        if let Some(state) = self.0.take() {
            state.store(IDLE, Ordering::Release);
        }
    }
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        if let Some(state) = self.0 {
            state.store(UNSETTLED, Ordering::Release);
        }
    }
}

impl AccountOwner {
    pub(super) fn unsettled(&self) -> bool {
        self.state.load(Ordering::Acquire) == UNSETTLED
    }

    /// Call before settlement: a cancellation that dropped an entered
    /// command left it unsettled. A cancellation before the command entered
    /// interrupted no account work.
    pub(super) fn note_cancel<T>(&self, result: &Result<T>) {
        if matches!(result, Err(Failure("setup_cancelled"))) && self.unsettled() {
            self.cancelled.store(true, Ordering::Release);
        }
    }

    /// Whether Ctrl+C interrupted an account command since the last call.
    pub(super) fn take_cancelled(&self) -> bool {
        self.cancelled.swap(false, Ordering::AcqRel)
    }

    fn enter(&self, expected: u8) -> Result<Attempt<'_>> {
        self.state
            .compare_exchange(expected, ACTIVE, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|state| {
                Failure(if state == ACTIVE {
                    "setup_account_busy"
                } else {
                    "setup_account_unsettled"
                })
            })?;
        Ok(Attempt(Some(&self.state)))
    }

    pub(super) async fn run(&self, adb: &Adb, command: AccountCommand, deadline: Instant) -> Result<()> {
        bounded(deadline, async {
            let attempt = self.enter(IDLE)?;
            run(adb, command, deadline).await?;
            attempt.complete();
            Ok(())
        })
        .await
    }

    pub(super) async fn settle(&self, adb: &Adb, deadline: Instant) -> Result<()> {
        bounded(deadline, async {
            let attempt = self.enter(UNSETTLED)?;
            let (success, output) = adb
                .script("stop")
                .await
                .map_err(|_| Failure("setup_account_unsettled"))?;
            if !success || output != "echo-install: stopped\n" {
                return Err(Failure("setup_account_unsettled"));
            }
            attempt.complete();
            Ok(())
        })
        .await
    }
}

/// Observe public prompts while the authored command owns authentication. A
/// successful command may need no prompt (an existing account/link is retained).
pub(super) async fn guide(
    connection: &super::InstalledConnection,
    command: AccountCommand,
    deadline: Instant,
    now_unix: u64,
    mut present: impl FnMut(&super::Prompt) -> Result<()>,
    cancelled: &crate::Cancellation,
) -> Result<()> {
    let started = Instant::now();
    let forwards = connection.forward().await?;
    let result = {
        let provider = match command {
            AccountCommand::EnsureSignin | AccountCommand::Signin | AccountCommand::ApiKeyStatus => {
                super::Provider::Chatgpt
            }
            AccountCommand::Link => super::Provider::Portos,
        };
        let shown = AtomicBool::new(false);
        let pending = cancelled.until(connection.account(command));
        let prompts = observe(
            connection,
            &forwards,
            provider,
            deadline,
            (started, now_unix),
            (&shown, &mut present),
        );
        tokio::pin!(pending, prompts);
        let result = tokio::select! {
            biased;
            result = &mut pending => result,
            result = &mut prompts => result,
        };
        match result {
            // Once a code was shown, an account command that ends without
            // completing means the code was not used in time.
            Err(Failure("setup_account_failed")) if shown.load(Ordering::Acquire) => Err(Failure("setup_code_expired")),
            result => result,
        }
    };
    // Both futures are dropped before settlement. Local adb cancellation alone
    // cannot authorize another remote owner.
    connection.account.note_cancel(&result);
    // Always drain forward cleanup even when settlement fails, and give
    // cleanup refusals diagnostic priority.
    let settlement = connection.recover_account().await;
    let cleanup = forwards.close().await;
    settlement.and(cleanup).and(result)
}

async fn observe(
    connection: &super::InstalledConnection,
    forwards: &super::ForwardSession,
    provider: super::Provider,
    deadline: Instant,
    clock: (Instant, u64),
    (shown, present): (&AtomicBool, &mut impl FnMut(&super::Prompt) -> Result<()>),
) -> Result<()> {
    let (started, now_unix) = clock;
    let mut events = bounded(deadline, async {
        loop {
            let connected = match connection.pairing().await {
                Ok(pairing) => forwards.screen(&pairing, deadline).await,
                Err(error) => Err(error),
            };
            match connected {
                Ok(events) => return Ok(events),
                // Signin creates its own screen listener/pairing file after
                // acquiring the stopped runtime's account lease. Poll only
                // startup absence/transport failures, never malformed frames.
                Err(Failure("setup_private_unavailable" | "setup_observation_failed")) => {
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
                Err(error) => return Err(error),
            }
        }
    })
    .await?;
    let mut expiry = deadline;
    loop {
        let now = now_unix.saturating_add(started.elapsed().as_secs());
        let expired = Failure(if expiry < deadline {
            "setup_code_expired"
        } else {
            "setup_timeout"
        });
        let prompt = match tokio::time::timeout_at(expiry, events.next_prompt(provider, now)).await {
            Err(_) => return Err(expired),
            // After a code is shown the account command owns the result. Its
            // screen stream ends with it (the host stops the sign-in child), so
            // wait for that result, or for the shown code to expire.
            Ok(Err(Failure("setup_observation_failed" | "setup_screen_closed"))) if shown.load(Ordering::Acquire) => {
                tokio::time::sleep_until(expiry).await;
                return Err(expired);
            }
            Ok(prompt) => prompt?,
        };
        expiry = prompt.expiry(started, now_unix).unwrap_or(deadline).min(deadline);
        if Instant::now() >= expiry {
            return Err(Failure("setup_code_expired"));
        }
        present(&prompt)?;
        shown.store(true, Ordering::Release);
        events.presented(prompt);
    }
}

/// Fixed authored shell operations; caller text never becomes remote shell code.
#[derive(Clone, Copy)]
pub enum AccountCommand {
    /// Keep an existing `ChatGPT` account, signing in only when absent.
    EnsureSignin,
    /// Deliberately reauthenticate after the runtime reports relink required.
    Signin,
    /// Ask the running bridge's existing link owner to link Port OS.
    Link,
    /// In `api_key` mode, confirm the stopped bridge reports `mode: api-key`.
    /// Presents no prompt and never reads or prints the key.
    ApiKeyStatus,
}

impl AccountCommand {
    pub(super) fn context(self, error: Failure) -> Failure {
        match (self, error.0) {
            (Self::EnsureSignin | Self::Signin, "setup_timeout") => Failure("setup_chatgpt_timeout"),
            (Self::Link, "setup_timeout") => Failure("setup_portos_timeout"),
            (Self::EnsureSignin | Self::Signin, "setup_code_expired") => Failure("setup_chatgpt_code_expired"),
            (Self::Link, "setup_code_expired") => Failure("setup_portos_code_expired"),
            _ => error,
        }
    }

    fn operation(self) -> &'static str {
        match self {
            Self::EnsureSignin => "ensure-signin",
            Self::Signin => "signin",
            Self::Link => "link",
            Self::ApiKeyStatus => "api-key-status",
        }
    }
}

pub(super) async fn run(adb: &Adb, command: AccountCommand, deadline: Instant) -> Result<()> {
    bounded(deadline, async {
        let operation = command.operation();
        let (success, output) = adb
            .script(operation)
            .await
            .map_err(|_| Failure("setup_account_failed"))?;
        // Neither a screen Ready frame nor an adb exit without the authored
        // completion frame proves that the account command completed.
        if !success || output != format!("echo-install: {operation} completed\n") {
            return Err(Failure("setup_account_failed"));
        }
        Ok(())
    })
    .await
}
