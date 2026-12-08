//! One pending account operation for the lifetime of paired Settings.
use crate::{
    Error, bridge_codex::HostOptions, bridge_mcp::bridge_presentation::Presentation, bridge_operator::screen_account,
    bridge_trace::Trace,
};
use echo_config::LiveMode;
use echo_screen_contract::UiState;
use echo_screen_contract::settings_v2::{
    OpenAiAccountV2, OpenAiApiKeyStatusV2, OpenAiLinkStatusV2 as LinkStatus, PortosActionV2 as Action,
    PortosChallengeV2, PortosOperationStartedV2, PortosOperationStateV2 as OperationState, PortosOperationV2,
    SettingsErrorV2, SettingsVersionV2,
};
use echo_screen_server::SettingsReply;
use echo_signin::{OperatorCommand, signin_codex::AccountError};
use serde_json::{Value, json};
use std::{cell::Cell, future::Future, pin::Pin, time::SystemTime};
use tokio::{sync::watch, time::Instant};

use super::account_voice::AccountVoice;

struct State {
    snapshot: OpenAiAccountV2,
    queued: Option<Action>,
    /// `api_key` mode has no sign-in to start or end from Settings.
    api_key: bool,
    recovery: Option<Recovery>,
    attempt: u64,
    /// Random per bridge lifetime, so a restarted bridge never reissues an old attempt id.
    lifetime: u64,
    deadline: Option<Instant>,
    stop: Option<Stop>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    Cancel,
    Renew,
}

struct Recovery {
    message: &'static str,
    checking: bool,
}

const RELINK: &str = "Sign in to ChatGPT.";
const SIGNOUT_TRIGGER: &str = "settings";

impl State {
    fn setup_signed_in(&self) -> Option<bool> {
        if self.api_key {
            return Some(true);
        }
        match self.snapshot.link_status {
            LinkStatus::Linked => Some(true),
            LinkStatus::LinkRequired if self.recovery.is_some() => Some(false),
            _ => None,
        }
    }

    fn attempt_id(&self) -> String {
        format!("attempt-{}-{:016x}", self.attempt, self.lifetime)
    }
}

/// `RandomState` seeds from the operating system, so each process draws its own token.
fn lifetime_token() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    hasher.finish()
}

#[derive(Clone)]
pub(crate) struct Account(watch::Sender<State>, Presentation, Trace, AccountVoice);

tokio::task_local! {
    static CURRENT: Account;
}

impl Account {
    pub fn new(mode: LiveMode, presentation: Presentation, trace: Trace) -> Self {
        Self(
            watch::channel(State {
                snapshot: OpenAiAccountV2 {
                    version: SettingsVersionV2,
                    // Both modes observe the admitting account read. In
                    // `api_key` mode it reports whether the app server holds the key.
                    link_status: LinkStatus::Checking,
                    operation_state: OperationState::Idle,
                    challenge: None,
                    api_key: None,
                },
                queued: None,
                api_key: mode == LiveMode::ApiKey,
                recovery: None,
                attempt: 0,
                lifetime: lifetime_token(),
                deadline: None,
                stop: None,
            })
            .0,
            presentation,
            trace.clone(),
            AccountVoice::new(Some(trace)),
        )
    }

    pub(crate) fn voice(&self) -> &AccountVoice {
        &self.3
    }

    /// Only a linked `ChatGPT` sign-in has an account voice to read.
    pub(crate) fn voice_readable(&self) -> bool {
        let state = self.0.borrow();
        !state.api_key && state.snapshot.link_status == LinkStatus::Linked
    }

    /// `api_key` comes from the settings host, which owns the configured file.
    pub fn snapshot(&self, api_key: Option<OpenAiApiKeyStatusV2>) -> SettingsReply {
        let mut snapshot = self.0.borrow().snapshot.clone();
        snapshot.api_key = api_key;
        SettingsReply::OpenAiSnapshot(snapshot)
    }

    pub fn start(&self, request: PortosOperationV2) -> SettingsReply {
        let action = match request {
            PortosOperationV2::Link { .. } => Action::Link,
            PortosOperationV2::Unlink { .. } => Action::Unlink,
        };
        if self.enqueue(action, false) {
            if action == Action::Unlink {
                self.event("auth.signout_requested", Some(SIGNOUT_TRIGGER));
            }
            SettingsReply::AccountStarted(PortosOperationStartedV2 {
                version: SettingsVersionV2,
                operation: action,
            })
        } else {
            SettingsReply::AccountConflict(SettingsErrorV2 {
                version: SettingsVersionV2,
                message: "OpenAI account operation is unavailable in the current state".into(),
            })
        }
    }

    pub(crate) fn setup_signed_in(&self) -> Option<bool> {
        self.0.borrow().setup_signed_in()
    }

    pub(crate) async fn setup_changed(&self, previous: Option<bool>) {
        let _ = self
            .0
            .subscribe()
            .wait_for(|state| state.setup_signed_in() != previous)
            .await;
    }

    pub(crate) fn relink_start(&self) -> bool {
        self.enqueue(Action::Link, true)
    }

    pub(crate) fn recovery_status(&self) -> Value {
        let state = self.0.borrow();
        let status = if state.api_key {
            "unavailable"
        } else if let Some(recovery) = &state.recovery {
            if recovery.checking {
                "checking"
            } else if state.snapshot.operation_state == OperationState::Linking {
                if let Some(challenge) = &state.snapshot.challenge
                    && state.deadline.is_some_and(|deadline| Instant::now() < deadline)
                {
                    return json!({
                        "state": "pending",
                        "verification_uri": challenge.verification_uri,
                        "user_code": challenge.user_code,
                        "expires_at_unix": challenge.expires_at_unix,
                    });
                }
                "starting"
            } else {
                "relink_required"
            }
        } else if state.snapshot.link_status == LinkStatus::Linked {
            "ready"
        } else {
            "unavailable"
        };
        json!({ "state": status })
    }

    pub(crate) fn stop_recovery(&self, attempt_id: &str, renew: bool) {
        self.0.send_if_modified(|state| {
            if state.recovery.is_none()
                || state.snapshot.challenge.is_none()
                || state.deadline.is_none_or(|deadline| Instant::now() >= deadline)
                || attempt_id != state.attempt_id()
            {
                return false;
            }
            state.stop = Some(if renew { Stop::Renew } else { Stop::Cancel });
            state.snapshot.challenge = None;
            let _ = self.project(state);
            true
        });
    }

    fn enqueue(&self, action: Action, recovery_only: bool) -> bool {
        let (required, active) = match action {
            Action::Link => (LinkStatus::LinkRequired, OperationState::Linking),
            Action::Unlink => (LinkStatus::Linked, OperationState::Unlinking),
        };
        self.0.send_if_modified(|state| {
            if state.api_key
                || state.snapshot.link_status != required
                || (recovery_only && state.recovery.is_none())
                || state.recovery.as_ref().is_some_and(|recovery| recovery.checking)
                || matches!(
                    state.snapshot.operation_state,
                    OperationState::Linking | OperationState::Unlinking
                )
            {
                return false;
            }
            let Some(attempt) = state.attempt.checked_add(1) else {
                return false;
            };
            state.attempt = attempt;
            state.snapshot.operation_state = active;
            state.queued = Some(action);
            let _ = self.project(state);
            true
        })
    }

    /// Update the latch after the voice account is rejected or admitted.
    pub(crate) fn relink(&self, required: bool) -> Result<(), Error> {
        let mut result = Ok(());
        self.0.send_if_modified(|state| {
            if required {
                state.snapshot.link_status = LinkStatus::LinkRequired;
                let recovery = state.recovery.get_or_insert(Recovery {
                    message: RELINK,
                    checking: false,
                });
                if recovery.checking {
                    recovery.message = "ChatGPT still needs sign-in. Sign in to try again.";
                    recovery.checking = false;
                }
            } else if state.recovery.take().is_none() {
                return false;
            }
            result = self.project(state);
            true
        });
        result
    }

    fn project(&self, state: &State) -> Result<(), Error> {
        self.1.openai(state.recovery.as_ref().map(|recovery| {
            if let Some(challenge) = &state.snapshot.challenge {
                UiState::OpenAiSignin {
                    attempt_id: state.attempt_id(),
                    user_code: challenge.user_code.clone(),
                    verification_uri: challenge.verification_uri.clone(),
                    expires_at_unix: challenge.expires_at_unix,
                    muted: false,
                }
            } else {
                let linking = state.snapshot.operation_state == OperationState::Linking;
                let message = if state.stop == Some(Stop::Cancel) {
                    "Cancelling ChatGPT sign-in…"
                } else if linking {
                    "Getting a ChatGPT sign-in code…"
                } else if recovery.checking {
                    "Checking ChatGPT sign-in…"
                } else {
                    recovery.message
                };
                UiState::OpenAiRelink {
                    message: message.into(),
                    starting: linking || recovery.checking,
                    muted: false,
                }
            }
        }))
    }

    pub async fn scope<T>(&self, future: impl Future<Output = T>) -> T {
        CURRENT.scope(self.clone(), future).await
    }

    async fn requested(&self) {
        let _ = self.0.subscribe().wait_for(|state| state.queued.is_some()).await;
    }

    /// Wait on the signed-out screen or service a queued request after the voice owner has stopped.
    pub async fn handoff(
        &self,
        host: &HostOptions<'_>,
        mut cancelled: Pin<&mut impl Future<Output = ()>>,
        signed_out: bool,
    ) -> bool {
        use super::settings_restart::replacement_requested;
        loop {
            tokio::select! {
                biased;
                () = cancelled.as_mut() => return false,
                () = replacement_requested() => return false,
                () = self.requested() => (),
                () = std::future::ready(()), if !signed_out => return false,
            }
            let stopping = Cell::new(false);
            let readmit = self
                .operate(host, async {
                    tokio::select! {
                        () = cancelled.as_mut() => (),
                        () = replacement_requested() => (),
                    }
                    stopping.set(true);
                })
                .await;
            if stopping.get() || readmit {
                return !stopping.get();
            }
        }
    }

    async fn operate(&self, host: &HostOptions<'_>, cancelled: impl Future<Output = ()>) -> bool {
        let mut action = None;
        self.0.send_if_modified(|state| {
            action = state.queued.take();
            action.is_some()
        });
        let Some(action) = action else { return false };
        let command = match action {
            Action::Link => OperatorCommand::Signin { browser: false },
            Action::Unlink => OperatorCommand::Signout,
        };
        if action == Action::Link {
            self.event("auth.signin_started", None);
        }
        let stopping = async {
            tokio::select! {
                biased;
                () = cancelled => (),
                _ = async { self.0.subscribe().wait_for(|state| state.stop.is_some()).await.map(|_| ()) } => (),
            }
        };
        let result = screen_account(host, command, stopping, |prompt, remaining| {
            let code = prompt.code.as_ref().ok_or(AccountError::InvalidResponse)?;
            let expires_at_unix = crate::bridge_time::now()
                .checked_add(remaining)
                .ok_or(AccountError::Output)?
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_err(|_| AccountError::Output)?
                .as_secs();
            self.0.send_modify(|state| {
                state.deadline = Some(Instant::now() + remaining);
                state.snapshot.challenge = Some(PortosChallengeV2 {
                    verification_uri: prompt.url.clone(),
                    user_code: code.clone(),
                    expires_at_unix,
                });
                let _ = self.project(state);
            });
            Ok(())
        })
        .await;
        if action == Action::Unlink && result.is_ok() {
            // A deliberate sign-out must not come back from a last-good copy.
            crate::bridge_state::forget(crate::bridge_state::Item::ChatgptAuth);
        }
        self.settle(action, &result)
    }

    fn settle(&self, action: Action, result: &Result<(), Error>) -> bool {
        let mut readmit = true;
        let mut cancelled = false;
        self.0.send_modify(|state| {
            state.snapshot.challenge = None;
            state.deadline = None;
            if let Some(stop) = state.stop.take()
                && *result != Err(Error::Unavailable)
            {
                cancelled = true;
                readmit = false;
                self.settle_stopped(state, stop);
                return;
            }
            if let Some(recovery) = &mut state.recovery {
                recovery.checking = result.is_ok();
                recovery.message = match result {
                    Ok(()) => RELINK,
                    Err(Error::Deadline) => "ChatGPT sign-in code expired. Sign in for a new code.",
                    Err(Error::Authorization) => "ChatGPT sign-in was rejected. Sign in to try again.",
                    Err(_) => "ChatGPT sign-in is unavailable. Sign in to try again.",
                };
                readmit = recovery.checking;
            }
            state.snapshot.operation_state = match result {
                Ok(()) => {
                    state.snapshot.link_status = match action {
                        Action::Link if state.recovery.is_some() => LinkStatus::Checking,
                        Action::Link => LinkStatus::Linked,
                        Action::Unlink => LinkStatus::LinkRequired,
                    };
                    OperationState::Idle
                }
                Err(Error::Deadline) => OperationState::Expired,
                Err(_) => OperationState::Failed,
            };
            let _ = self.project(state);
        });
        let result = if cancelled { &Err(Error::Control) } else { result };
        let (event, reason) = receipt(action, result);
        self.event(event, reason);
        if action == Action::Link && result.is_ok() {
            crate::bridge_voice::connection::signin_completed();
        }
        readmit
    }

    fn settle_stopped(&self, state: &mut State, stop: Stop) {
        if stop == Stop::Renew
            && let Some(attempt) = state.attempt.checked_add(1)
        {
            state.attempt = attempt;
            state.queued = Some(Action::Link);
        } else {
            state.snapshot.operation_state = OperationState::Idle;
            if let Some(recovery) = &mut state.recovery {
                recovery.message = "ChatGPT sign-in cancelled. Sign in for a new code.";
            }
        }
        let _ = self.project(state);
    }

    fn event(&self, event: &str, reason: Option<&str>) {
        let fields = reason.map_or_else(|| serde_json::json!({}), |reason| serde_json::json!({"reason":reason}));
        let _ = self.2.clone().record(event, None, fields);
    }
}

/// The receipt of a settled account operation; paired Settings sends every sign-out.
fn receipt(action: Action, result: &Result<(), Error>) -> (&'static str, Option<&'static str>) {
    let failed = match action {
        Action::Link => "auth.signin_failed",
        Action::Unlink => "auth.signout_failed",
    };
    match (action, result) {
        (Action::Link, Ok(())) => ("auth.signin_completed", None),
        (Action::Unlink, Ok(())) => ("auth.signed_out", Some(SIGNOUT_TRIGGER)),
        (Action::Link, Err(Error::Deadline)) => ("auth.signin_expired", None),
        (Action::Unlink, Err(Error::Deadline)) => (failed, Some("deadline")),
        (_, Err(Error::Authorization)) => (failed, Some("authorization")),
        (_, Err(Error::Control)) => (failed, Some("cancelled")),
        (_, Err(_)) => (failed, Some("unavailable")),
    }
}

pub(crate) fn owns_relink() -> bool {
    CURRENT.try_with(|account| !account.0.borrow().api_key).unwrap_or(false)
}

/// Status comes from the same account read that admits the voice generation.
pub(crate) fn observed(result: Result<(), AccountError>) {
    let status = match result {
        Ok(()) => LinkStatus::Linked,
        Err(AccountError::Authorization) => LinkStatus::LinkRequired,
        Err(_) => return,
    };
    let _ = CURRENT.try_with(|account| {
        account.0.send_if_modified(|state| {
            if matches!(state.snapshot.link_status, LinkStatus::Unavailable) || state.snapshot.link_status == status {
                return false;
            }
            state.snapshot.link_status = status;
            true
        });
    });
}

/// The account voice this runtime's Settings and voice owner share.
pub(crate) fn voice() -> Option<AccountVoice> {
    CURRENT.try_with(|account| account.3.clone()).ok()
}

/// Share the settled voice boundary with settings restart without requesting exec.
pub(crate) async fn requested() {
    if let Ok(account) = CURRENT.try_with(Clone::clone) {
        account.requested().await;
    } else {
        std::future::pending::<()>().await;
    }
}

#[cfg(test)]
#[path = "setup_signin_test.rs"]
mod setup_signin_test;
