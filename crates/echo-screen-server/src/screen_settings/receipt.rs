use crate::screen_core::Core;
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};
use tokio::sync::{Mutex, oneshot, watch};

pub(super) async fn wait(
    mut response: oneshot::Receiver<Response>,
    stop: watch::Receiver<bool>,
    drain: watch::Receiver<Option<tokio::time::Instant>>,
    activation: Option<&Mutex<Core>>,
) -> Response {
    let unavailable = || StatusCode::SERVICE_UNAVAILABLE.into_response();
    tokio::select! {
        biased;
        () = crate::cancelled(stop) => {},
        () = crate::draining(drain) => {},
        result = &mut response => return result.unwrap_or_else(|_| unavailable()),
    }
    // Read any completed gallery commit before deciding whether to discard
    // its new tree. A commit that wins the lock also sends its reply there.
    if let Some(core) = activation {
        let _core = core.lock().await;
        return response.try_recv().unwrap_or_else(|_| unavailable());
    }
    unavailable()
}
