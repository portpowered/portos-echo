//! The page's connections. Unlike a settings transaction, changing one waits:
//! for the one-time page's listener to open or close.
use super::{SettingsOperation, SettingsReply, SettingsRequest};
use crate::screen_http::authorized;
use axum::{http::StatusCode, response::IntoResponse};
use echo_screen_contract::settings_v2::{ConnectionAppRequestV2, ConnectionKeyRequestV2, ConnectionOperationV2};

/// What the page asks of the connections owner. The name comes from the route;
/// the owner checks it.
pub enum ConnectionsRequest {
    Read,
    Operate(ConnectionOperationV2),
    Key(String, ConnectionKeyRequestV2),
    App(String, ConnectionAppRequestV2),
}

impl SettingsRequest {
    #[must_use]
    pub fn is_connections(&self) -> bool {
        matches!(self.operation, SettingsOperation::Connections(_))
    }

    /// Run one connections request. Like [`Self::commit`], it is admitted and
    /// done under the pairing lock, so a revoked page changes nothing; the
    /// owner's waits are short and never for a person.
    pub async fn connections(self, work: impl AsyncFnOnce(ConnectionsRequest) -> SettingsReply) {
        let core = self.core.lock().await;
        if self.reply.is_closed() {
            return;
        }
        let response = if self.uri.as_ref().is_none_or(|uri| !authorized(&core, uri)) {
            StatusCode::UNAUTHORIZED.into_response()
        } else if let SettingsOperation::Connections(request) = self.operation
            && !*self.stop.borrow()
            && self.drain.borrow().is_none()
            && core.accepting()
        {
            work(request).await.into_response()
        } else {
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        };
        drop(core);
        let _ = self.reply.send(response);
    }
}
