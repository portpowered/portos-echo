//! Owned local forwards and read-only setup observers. Completion belongs to the command owner,
//! never to an arbitrary screen message or a closed SSE connection.
mod account;
mod confirmation;
mod connection;
mod events;
mod forward;
mod http;
mod prompt;
mod wake;

pub use account::AccountCommand;
pub use confirmation::{ConfirmationEvidence, WakeConfirmation};
pub use connection::InstalledConnection;
pub(crate) use connection::{installed_auth_mode, screen_ready};
pub(crate) use forward::CallbackForward;
pub use forward::ForwardSession;
pub use http::{Health, ScreenEvents, camera_check, health, link_required};
pub(crate) use http::{exchange, paired};
pub use prompt::{Prompt, Provider};
pub use wake::{WakeAttempt, WakeEvidence};

use crate::{Failure, Result, adb::Adb, cli::InstallPath};
use std::time::Duration;

/// How often setup reads health while the Echo screen guides sign-in.
const SIGNIN_POLL: Duration = Duration::from_secs(2);

impl InstalledConnection {
    /// Guide an installed bridge through exclusive signin, runtime/link and a
    /// fresh wake/run attempt. All operations retain this connection's selected
    /// device and absolute deadline. Authentication and grant mutations remain
    /// with the authored shell and the bridge's existing account/grant owners.
    /// Returned account failures settle remote ownership before returning.
    /// Dropping the future still requires explicit account settlement.
    /// # Errors
    /// Fixed lifecycle, account, observation, presentation or cleanup categories.
    pub async fn guide(
        &self,
        now_unix: u64,
        present: impl FnMut(&Prompt) -> Result<()>,
        ask_wake: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        self.guide_cancellable(now_unix, present, ask_wake, &crate::Cancellation::default())
            .await
    }

    /// Orderly cancellation settles account ownership and awaits forward cleanup.
    /// # Errors
    /// Fixed setup or cleanup categories; cleanup refusal takes priority.
    pub async fn guide_cancellable(
        &self,
        now_unix: u64,
        mut present: impl FnMut(&Prompt) -> Result<()>,
        mut ask_wake: impl FnMut() -> Result<()>,
        cancelled: &crate::Cancellation,
    ) -> Result<()> {
        let started = tokio::time::Instant::now();
        self.sign_in(now_unix, started, &mut present, cancelled).await?;
        let forwards = self.forward().await?;
        let required = cancelled
            .until(async {
                let pairing = self.pairing().await?;
                forwards.link_required(&pairing, self.deadline).await
            })
            .await;
        let required = forwards.close().await.and(required)?;
        if required {
            let now = now_unix.saturating_add(started.elapsed().as_secs());
            // A link that fails or is cut off (for example by a refused screen
            // frame) is settled by stopping the bridge; hand it back after that.
            let linked = account::guide(self, AccountCommand::Link, self.deadline, now, &mut present, cancelled)
                .await
                .map_err(|error| AccountCommand::Link.context(error));
            if let Err(error) = linked {
                return Err(self.hand_back(error).await);
            }
        }
        if !self.runtime(cancelled).await?.runtime_ready() {
            return Err(Failure("setup_relink_required"));
        }
        if self.adb.owner() == InstallPath::A2 {
            // The installed process can present sign-in before voice admission.
            // Only the boot supervisor can confirm that the slot stabilized.
            cancelled
                .until(crate::install::a2::started(
                    &self.adb,
                    self.expected_version()?,
                    self.deadline,
                ))
                .await?;
        }
        let wake = cancelled
            .until(WakeConfirmation::selected(self.adb.clone(), self.deadline))
            .await?;
        ask_wake()?;
        cancelled.until(wake.wait()).await?;
        Ok(())
    }

    async fn sign_in(
        &self,
        now_unix: u64,
        started: tokio::time::Instant,
        present: &mut impl FnMut(&Prompt) -> Result<()>,
        cancelled: &crate::Cancellation,
    ) -> Result<()> {
        if self.auth_mode() == crate::install::api_key::AuthMode::ApiKey {
            // No ChatGPT sign-in exists in api_key mode. The bridge must still
            // report its configured mode; a refused key is not resumable here.
            self.verify_api_key(cancelled).await?;
            if self.runtime(cancelled).await?.relink_required {
                return Err(Failure("setup_api_key_rejected"));
            }
            Ok(())
        } else if self.adb.owner() == InstallPath::A2 && !self.host_signin {
            self.on_device(cancelled).await
        } else {
            self.chatgpt(now_unix, started, present, cancelled).await
        }
    }

    /// The Echo's own setup card signs in: hand the bridge over, then wait
    /// until it reports a signed-in, admitted runtime. Nothing parks while
    /// the operator signs in, so the device role keeps serving Wi-Fi, and an
    /// interrupted wait leaves no account owner on the device.
    async fn on_device(&self, cancelled: &crate::Cancellation) -> Result<()> {
        self.recover_account().await?;
        cancelled.until(async { Ok(()) }).await?;
        crate::install::a2::hand_over(&self.adb, self.deadline).await?;
        let version = self.expected_version()?;
        cancelled
            .until(crate::install::a2::startup(&self.adb, version, self.deadline))
            .await?;
        let forwards = self.forward().await?;
        let signed = cancelled.until(signed_in(&forwards, self.deadline)).await;
        forwards
            .close()
            .await
            .and(signed)
            .map_err(|error| AccountCommand::EnsureSignin.context(error))
    }

    async fn authenticate(
        &self,
        command: AccountCommand,
        now_unix: u64,
        present: &mut impl FnMut(&Prompt) -> Result<()>,
        cancelled: &crate::Cancellation,
    ) -> Result<()> {
        // An earlier dropped account owner must be settled explicitly. Do not
        // bypass it with a new lifecycle operation or a replacement connection.
        self.recover_account().await?;
        cancelled.until(async { Ok(()) }).await?;
        self.stop().await?;
        let signed = account::guide(self, command, self.deadline, now_unix, present, cancelled)
            .await
            .map_err(|error| command.context(error));
        if let Err(error) = signed {
            return Err(self.hand_back(error).await);
        }
        cancelled.until(async { Ok(()) }).await?;
        self.start().await
    }

    /// A failed A2 account step (sign-in or Port OS link) resumes the
    /// supervisor once its account work is settled: an account command that
    /// fails or is dropped is settled by the authored stop. The signed-out
    /// core then waits for sign-in on the screen (`bridge.awaiting_signin`
    /// keeps its slot healthy, decisions 2026-12-07), and the device role
    /// serves `echo-setup wifi` again, so a sign-in that failed for lack of
    /// Wi-Fi can be fixed and resumed. An unsettled attempt keeps the park.
    /// Ctrl+C that interrupted an account command in flight keeps the park
    /// too and reports `setup_account_cancelled` (ADR 0041); any other
    /// cancellation is resumed by the installer (`install::a2::resumed`).
    /// A hand-back that fails takes priority: the supervisor is still parked.
    async fn hand_back(&self, error: Failure) -> Failure {
        if self.adb.owner() != InstallPath::A2 || self.account.unsettled() {
            return error;
        }
        if error == Failure("setup_cancelled") {
            return if self.account.take_cancelled() {
                Failure("setup_account_cancelled")
            } else {
                error
            };
        }
        // The setup deadline may have passed already; resuming is cleanup.
        match tokio::time::timeout(Duration::from_secs(20), self.adb.script("start")).await {
            Ok(Ok((true, _))) => error,
            _ => Failure("start_failed"),
        }
    }

    async fn chatgpt(
        &self,
        now_unix: u64,
        started: tokio::time::Instant,
        present: &mut impl FnMut(&Prompt) -> Result<()>,
        cancelled: &crate::Cancellation,
    ) -> Result<()> {
        self.authenticate(AccountCommand::EnsureSignin, now_unix, present, cancelled)
            .await?;
        if self.runtime(cancelled).await?.relink_required {
            let now = now_unix.saturating_add(started.elapsed().as_secs());
            self.authenticate(AccountCommand::Signin, now, present, cancelled)
                .await?;
            if self.runtime(cancelled).await?.relink_required {
                return Err(Failure("setup_relink_required"));
            }
        }
        Ok(())
    }

    async fn verify_api_key(&self, cancelled: &crate::Cancellation) -> Result<()> {
        self.recover_account().await?;
        cancelled.until(async { Ok(()) }).await?;
        self.stop().await?;
        let result = cancelled.until(self.account(AccountCommand::ApiKeyStatus)).await;
        self.account.note_cancel(&result);
        self.recover_account().await?;
        if let Err(error) = result {
            let error = if error == Failure("setup_cancelled") {
                error
            } else {
                Failure("setup_api_key_unconfirmed")
            };
            return Err(self.hand_back(error).await);
        }
        cancelled.until(async { Ok(()) }).await?;
        self.start().await
    }

    async fn runtime(&self, cancelled: &crate::Cancellation) -> Result<Health> {
        let forwards = self.forward().await?;
        let a2 = self.adb.owner() == InstallPath::A2;
        let result = cancelled
            .until(admitted(self.deadline, a2, || forwards.health(self.deadline)))
            .await;
        // Even deadline expiry must drain this invocation's allocations before
        // its terminal result; never remove unrelated forwards or raw logs.
        forwards.close().await.and(result)
    }

    pub(crate) async fn stop(&self) -> Result<()> {
        stop(&self.adb, self.deadline).await
    }
}

/// Poll health until the bridge is signed in and admits voice. Health stays
/// `relink_required` while the Echo's setup card waits for `ChatGPT`.
async fn signed_in(forwards: &ForwardSession, deadline: tokio::time::Instant) -> Result<()> {
    wake::bounded(deadline, async {
        loop {
            match forwards.health(deadline).await {
                Ok(health) if health.kill_switch => return Err(Failure("setup_kill_switch")),
                Ok(health) if health.runtime_ready() => return Ok(()),
                // The bridge restarts after sign-in; its listener comes back.
                Ok(_) | Err(Failure("setup_observation_failed")) => {}
                Err(error) => return Err(error),
            }
            tokio::time::sleep(SIGNIN_POLL).await;
        }
    })
    .await
}

/// Poll health until the bridge admits voice (`bridge.ready` sets Wyoming
/// connected) or needs sign-in. Setup asks for a wake only after this.
async fn admitted<F: Future<Output = Result<Health>>>(
    deadline: tokio::time::Instant,
    a2: bool,
    mut observe: impl FnMut() -> F,
) -> Result<Health> {
    let polled = wake::bounded(deadline, async {
        loop {
            let observed = match observe().await {
                Ok(observed) => observed,
                Err(Failure("setup_observation_failed")) if a2 => {
                    // The verified process may still be binding the health listener.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
                Err(error) => return Err(error),
            };
            if observed.kill_switch {
                return Err(Failure("setup_kill_switch"));
            }
            if observed.runtime_ready() || observed.relink_required {
                return Ok(observed);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    // Name the stage: no wake was asked for yet, so a wake did not time out.
    polled.map_err(|error| match error {
        Failure("setup_timeout") => Failure("setup_voice_unready"),
        error => error,
    })
}

pub(crate) async fn stop(adb: &Adb, deadline: tokio::time::Instant) -> Result<()> {
    wake::bounded(deadline, async {
        let (success, output) = adb.script("stop").await?;
        if !success || output != "echo-install: stopped\n" {
            return Err(Failure("stop_failed"));
        }
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests;
