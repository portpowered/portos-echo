//! The Settings page's connections owner. It works on the same files and the
//! same board as a call's owner, without an app server: a call renders the
//! saved list at its start, a running call follows the board, and a sign-in
//! that needs Codex waits for the voice's hand-off (`runner.rs`).
use super::{
    super::owner::{AppServer, Connections, ConnectionsOptions, SaveHook, until},
    attempt::Event,
    board::ConnectionBoard,
    inputs::Way,
    keys::Stored,
};
use crate::{Error, bridge_trace::Trace};
use echo_agent_api::ToolResult;
use echo_config::{ApprovalMode, BridgeConfig, Connection, ConnectionAuth};
use echo_screen_contract::settings_v2::{
    CatalogConnectionV2, ConnectionApprovalV2, ConnectionAuthV2, ConnectionOperationV2, ConnectionsV2,
    SavedConnectionV2, SettingsVersionV2,
};
use serde_json::Value;
use std::{path::PathBuf, sync::Arc, time::Duration};

/// Why the page's request was refused, in words for the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub String);

impl From<&str> for Refusal {
    fn from(text: &str) -> Self {
        Self(text.to_owned())
    }
}

/// Something the desk has to do; see [`ConnectionDesk::due`].
pub struct Due(Option<Event>);

pub struct ConnectionDesk {
    owner: Connections,
}

impl ConnectionDesk {
    /// `private` is where keys and the callback front's TLS pair are kept.
    #[must_use]
    pub fn new(
        base: BridgeConfig,
        options: ConnectionsOptions,
        private: PathBuf,
        save: SaveHook,
        board: ConnectionBoard,
    ) -> Self {
        let mut owner = Connections::new(base.clone(), options.clone(), private.clone(), Arc::clone(&save));
        board.offer(Box::new(move || {
            Connections::new(base.clone(), options.clone(), private.clone(), Arc::clone(&save))
        }));
        owner.board = board;
        Self { owner }
    }

    #[must_use]
    pub fn with_trace(mut self, trace: Option<Trace>) -> Self {
        self.owner = self.owner.with_screen(None, trace);
        self
    }

    /// The list with its states. Reading it makes a running call ask Codex again.
    #[must_use]
    pub fn snapshot(&self) -> ConnectionsV2 {
        let owner = &self.owner;
        owner.board.look();
        ConnectionsV2 {
            version: SettingsVersionV2,
            catalog: owner
                .offered()
                .into_iter()
                .map(|entry| CatalogConnectionV2 {
                    name: entry.name.clone(),
                    display_name: entry.display_name.clone(),
                    auth: entry.auth.iter().copied().map(auth_v2).collect(),
                    picture: entry.picture.clone(),
                    notice: entry.notice.clone(),
                    setup_url: entry.setup_url.clone(),
                    redirect_url: owner.app_redirect(entry),
                })
                .collect(),
            connections: owner.saved().iter().map(|connection| self.saved(connection)).collect(),
            signin: owner.board.card(),
            message: owner.board.message(),
        }
    }

    fn saved(&self, connection: &Connection) -> SavedConnectionV2 {
        SavedConnectionV2 {
            name: connection.name.clone(),
            display_name: connection.display_name.clone(),
            auth: auth_v2(connection.auth),
            status: self.owner.standing(connection),
            approval: match connection.approval {
                ApprovalMode::Approve => ConnectionApprovalV2::Approve,
                ApprovalMode::ReadOnly => ConnectionApprovalV2::ReadOnly,
            },
            key_set: self.owner.keys.read(&connection.name, connection.auth).is_some(),
            picture: self
                .owner
                .offered()
                .into_iter()
                .find(|entry| entry.name == connection.name)
                .and_then(|entry| entry.picture.clone()),
        }
    }

    /// Carry out one of the page's operations.
    ///
    /// # Errors
    /// The reason it was refused, for the page to show.
    pub async fn operate(&mut self, operation: ConnectionOperationV2) -> Result<ConnectionsV2, Refusal> {
        match operation {
            ConnectionOperationV2::Connect {
                name,
                url,
                auth,
                header,
                ..
            } => {
                let entry = self.owner.target(&name, url.as_deref(), auth.map(auth_of), header)?;
                // Codex's login needs an app server; a page for a key does not.
                if self.owner.way(&entry) == Way::Signin {
                    self.queue(entry).await?;
                } else {
                    accepted(&Box::pin(self.owner.connect_entry(&mut Files, entry)).await)?;
                }
            }
            ConnectionOperationV2::Cancel { .. } => {
                self.owner.cancel(&mut Files).await;
                self.owner.board.cancel(None);
                self.owner.board.say(None);
            }
            ConnectionOperationV2::Disconnect { name, .. } => {
                self.known(&name)?;
                self.owner.board.cancel(Some(&name));
                accepted(&Box::pin(self.owner.disconnect(&mut Files, &name)).await)?;
                self.owner.board.list_changed();
            }
            ConnectionOperationV2::SetApproval { name, approval, .. } => {
                self.known(&name)?;
                let mode = match approval {
                    ConnectionApprovalV2::Approve => ApprovalMode::Approve,
                    ConnectionApprovalV2::ReadOnly => ApprovalMode::ReadOnly,
                };
                accepted(&Box::pin(self.owner.approval(&mut Files, &name, mode)).await)?;
                self.owner.board.list_changed();
            }
        }
        Ok(self.snapshot())
    }

    /// Save the entry now, so the page and the voice list it, and leave its
    /// sign-in to the voice's hand-off.
    async fn queue(&mut self, entry: echo_config::SettingsConnection) -> Result<(), Refusal> {
        let own = self.owner.pending.as_ref().map(|attempt| attempt.id.as_str());
        if self.owner.board.busy(own) {
            return Err("Another sign-in is waiting for a phone. Finish or cancel that one first.".into());
        }
        if (self.owner.options.address)().is_err() {
            return Err("The Echo is not on Wi-Fi, so a phone cannot finish signing in.".into());
        }
        self.owner.cancel(&mut Files).await;
        self.owner
            .save_entry(&entry)
            .map_err(|_| Refusal::from("The service could not be saved."))?;
        self.owner.board.queue(entry);
        Ok(())
    }

    fn known(&self, name: &str) -> Result<(), Refusal> {
        let known = self.owner.saved().iter().any(|connection| connection.name == name);
        known
            .then_some(())
            .ok_or_else(|| "That service is not connected.".into())
    }

    /// Store a key typed on the Echo, for the waiting card, a saved connection
    /// or a catalog service.
    ///
    /// # Errors
    /// The reason it was refused, for the page to show.
    pub async fn store_key(&mut self, name: &str, key: &str) -> Result<ConnectionsV2, Refusal> {
        self.store(name, ConnectionAuth::Key, Stored::key(key)).await
    }

    /// Store the user's own app, as [`Self::store_key`] does a key.
    ///
    /// # Errors
    /// The reason it was refused, for the page to show.
    pub async fn store_app(&mut self, name: &str, id: &str, secret: &str) -> Result<ConnectionsV2, Refusal> {
        self.store(name, ConnectionAuth::OwnApp, Stored::app(id, secret)).await
    }

    async fn store(
        &mut self,
        name: &str,
        auth: ConnectionAuth,
        stored: Option<Stored>,
    ) -> Result<ConnectionsV2, Refusal> {
        let stored = stored.ok_or("That does not look complete. It is one line without spaces.")?;
        let waiting = self
            .owner
            .pending
            .as_ref()
            .and_then(|attempt| attempt.entry(name, auth));
        let entry = match waiting {
            Some(entry) => entry,
            None => self.owner.target(name, None, Some(auth), None)?,
        };
        self.owner
            .store(&mut Files, &entry, &stored)
            .await
            .map_err(|_| Refusal::from("The Echo could not save it. Try again."))?;
        if self.owner.pending.as_ref().is_some_and(|attempt| attempt.name == name) {
            self.owner.close_page(Duration::ZERO).await;
        }
        self.owner.board.cancel(Some(name));
        self.owner.board.list_changed();
        Ok(self.snapshot())
    }

    /// Wait until the desk's own one-time page has something to do. Cancellation
    /// safe; pending without a page.
    pub async fn due(&mut self) -> Due {
        let deadline = self.owner.deadline();
        tokio::select! {
            biased;
            event = self.owner.event() => Due(Some(event)),
            () = until(deadline) => Due(None),
        }
    }

    /// Do what [`Self::due`] returned. Not cancellation safe.
    pub async fn act(&mut self, due: Due) {
        match due.0 {
            Some(event) => {
                Box::pin(self.owner.act(&mut Files, event)).await;
                self.owner.board.list_changed();
            }
            None => Box::pin(self.owner.expire(&mut Files)).await,
        }
    }
}

/// The page's own app server: none. What Codex must learn it reads from the
/// saved files at the next call's start, or from a running call's owner.
struct Files;

impl AppServer for Files {
    fn thread(&self) -> &'static str {
        ""
    }

    fn request(&mut self, _method: &str, _params: Value) -> impl Future<Output = Result<Value, Error>> {
        std::future::ready(Ok(Value::Null))
    }

    fn await_login(&mut self, _name: Option<&str>) {}
}

fn accepted(result: &ToolResult) -> Result<(), Refusal> {
    if result.is_error {
        return Err(result.content["text"].as_str().unwrap_or_default().into());
    }
    Ok(())
}

fn auth_v2(auth: ConnectionAuth) -> ConnectionAuthV2 {
    match auth {
        ConnectionAuth::Oauth => ConnectionAuthV2::Oauth,
        ConnectionAuth::OwnApp => ConnectionAuthV2::OwnApp,
        ConnectionAuth::Key => ConnectionAuthV2::Key,
    }
}

fn auth_of(auth: ConnectionAuthV2) -> ConnectionAuth {
    match auth {
        ConnectionAuthV2::Oauth => ConnectionAuth::Oauth,
        ConnectionAuthV2::OwnApp => ConnectionAuth::OwnApp,
        ConnectionAuthV2::Key => ConnectionAuth::Key,
    }
}
