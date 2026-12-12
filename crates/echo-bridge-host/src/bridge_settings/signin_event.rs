//! A completed Settings sign-in, held for the voice runtime's connect earcon to take.
use std::{cell::Cell, future::Future};

tokio::task_local! { static SIGNIN: Cell<bool>; }

/// Hold sign-in completions made inside `work` for `take_signin`.
pub async fn signin_scope<T>(work: impl Future<Output = T>) -> T {
    SIGNIN.scope(Cell::default(), work).await
}

/// Note that a Settings sign-in completed; outside a scope nothing waits for it.
pub fn signin_completed() {
    let _ = SIGNIN.try_with(|signin| signin.set(true));
}

/// Whether a sign-in completed since the last take.
#[must_use]
pub fn take_signin() -> bool {
    SIGNIN.try_with(Cell::take).unwrap_or(false)
}
