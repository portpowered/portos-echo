//! The account this runtime's Settings and voice owner share, read through its task-local scope.
use super::{AccountVoice, CURRENT, LinkStatus};
use echo_signin::signin_codex::AccountError;

#[must_use]
pub fn owns_relink() -> bool {
    CURRENT.try_with(|account| !account.0.borrow().api_key).unwrap_or(false)
}

/// Status comes from the same account read that admits the voice generation.
pub fn observed(result: Result<(), AccountError>) {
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
#[must_use]
pub fn voice() -> Option<AccountVoice> {
    CURRENT.try_with(|account| account.3.clone()).ok()
}

/// Share the settled voice boundary with settings restart without requesting exec.
pub async fn requested() {
    if let Ok(account) = CURRENT.try_with(Clone::clone) {
        tokio::select! {
            () = account.requested() => (),
            () = account.4.requested() => (),
        }
    } else {
        std::future::pending::<()>().await;
    }
}
