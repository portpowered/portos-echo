//! Where each saved connection stands: what its files say, then what Codex last
//! reported. The voice's list and the Settings page read the same answer.
use super::super::owner::{AppServer, Connections, saved_tokens};
use crate::Error;
use echo_config::{Connection, ConnectionAuth};
use echo_screen_contract::settings_v2::ConnectionStatusV2 as Status;
use serde_json::{Value, json};

impl Connections {
    pub(crate) fn standing(&self, connection: &Connection) -> Status {
        let name = connection.name.as_str();
        if self.board.queued().as_deref() == Some(name) {
            return Status::Pending;
        }
        if connection.auth != ConnectionAuth::Oauth {
            match self.keys.read(name, connection.auth) {
                None => return Status::NeedsKey,
                Some(stored) if !self.keys.applied(name, &stored) => return Status::Pending,
                Some(_) => (),
            }
        }
        self.board.observed(name).unwrap_or_else(|| {
            let ready = connection.auth == ConnectionAuth::Key
                || self.codex_home().is_some_and(|home| saved_tokens(&home, name));
            if ready { Status::Connected } else { Status::NeedsSignin }
        })
    }

    /// Ask Codex where its servers stand and keep the answer on the board.
    pub(crate) async fn observe(&self, app: &mut impl AppServer) -> Result<(), Error> {
        let rows = statuses(app).await?;
        let observed = self.saved().into_iter().filter_map(|connection| {
            let row = rows.iter().find(|row| row["name"] == connection.name.as_str());
            reported(connection.auth, row).map(|status| (connection.name, status))
        });
        self.board.observe(observed.collect());
        Ok(())
    }

    /// Follow the Settings page during a call: render a list it changed, unless
    /// a login needs the callback in place, and ask Codex where its servers stand.
    pub(crate) async fn catch_up(&self, app: &mut impl AppServer, render: bool) {
        if render && !self.waiting() {
            let _ = self.render(app, None).await;
        }
        let _ = self.observe(app).await;
    }
}

/// Read every server's auth state, a few pages at most.
async fn statuses(app: &mut impl AppServer) -> Result<Vec<Value>, Error> {
    let mut data = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..4 {
        let mut params = json!({"detail": "toolsAndAuthOnly", "limit": 50});
        if let Some(cursor) = &cursor {
            params["cursor"] = json!(cursor);
        }
        let page = app.request("mcpServerStatus/list", params).await?;
        data.extend(page["data"].as_array().cloned().unwrap_or_default());
        match page["nextCursor"].as_str() {
            Some(next) if !next.is_empty() => cursor = Some(next.to_owned()),
            _ => break,
        }
    }
    Ok(data)
}

/// A saved server's state from its status row. Without a row a sign-in is
/// missing; for a key the row says nothing. Codex's `authStatus` is about OAuth
/// only, so a key goes by whether the server runs.
fn reported(auth: ConnectionAuth, row: Option<&Value>) -> Option<Status> {
    let key = auth == ConnectionAuth::Key;
    let Some(row) = row else {
        return (!key).then_some(Status::NeedsSignin);
    };
    Some(match (row["runtimeStatus"].as_str(), row["authStatus"].as_str()) {
        (Some("failed"), _) => Status::Error,
        (Some("authenticationRequired"), _) if key => Status::NeedsKey,
        (Some("authenticationRequired"), _) => Status::NeedsSignin,
        (_, Some("notLoggedIn" | "unknown") | None) if !key => Status::NeedsSignin,
        _ => Status::Connected,
    })
}

/// The state as `list_connections` names it.
pub(crate) fn word(status: Status) -> &'static str {
    match status {
        Status::Checking => "checking",
        Status::Connected => "connected",
        Status::NeedsSignin => "needs_sign_in",
        Status::NeedsKey => "needs_key",
        Status::Pending => "ready_after_this_conversation",
        Status::Error => "error",
    }
}
