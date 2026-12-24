//! A device-side sign-in (design 4.2): the saved list gains the server, the
//! app server's config gets the phone's callback URL, the callback front
//! opens, and `mcpServer/oauth/login` returns the URL the screen draws as a QR
//! code. It ends in exactly one `connection.login` trace row: completed by
//! Codex, timed out, cancelled, replaced by another connect, or ended with the
//! call. Codex's own login is ended through its listener, with the denial a
//! browser would bring back for the same `state`.
use super::{
    credentials,
    fixed_name::{HOST, WayBack},
    owner::{AppServer, Connections, means, normal, portos_name},
    signin::{
        attempt::{Attempt, Phone, Redirect, Waiting, token},
        inputs::Way,
        one_time::{Ask, OneTime},
    },
    tools::{ConnectionSource, refused, said},
};
use crate::{
    Error,
    bridge_mcp::bridge_operations::{Operation, StartError},
};
use echo_agent_api::ToolResult;
use echo_config::{
    ConnectionAuth, SettingsConnection, connection_catalog, validate_connection_name, validate_connection_url,
};
use echo_contracts::secret::Secret;
use echo_screen_contract::{UiState, settings_v1::LinkStatusV1};
use serde_json::json;
use std::time::{Duration, UNIX_EPOCH};
use tokio::time::Instant;

/// How long the outcome stays on screen.
const DONE_SHOWN: Duration = Duration::from_secs(4);
/// Codex's own login outlives the bridge's, so the bridge always ends it first.
const CODEX_SLACK: Duration = Duration::from_secs(30);

/// Why a device-side connect did not start.
enum Failure {
    Save,
    /// The user's own app knows only the fixed name, which cannot be used now.
    Name,
    Start,
}

impl Failure {
    fn sentence(&self, display: &str) -> String {
        match self {
            Self::Save => format!("{display} could not be saved."),
            Self::Name => format!(
                "Your {display} app sends the phone back to {HOST}, and the Echo cannot use that name right now. \
                 Try again in a minute."
            ),
            Self::Start => format!("Signing in to {display} could not start."),
        }
    }
}

impl Connections {
    pub(super) async fn connect(&mut self, app: &mut impl AppServer, spoken: &str, url: Option<&str>) -> ToolResult {
        match self.source(spoken, url) {
            ConnectionSource::Device => Box::pin(self.connect_device(app, spoken, url)).await,
            ConnectionSource::ChatGpt => Box::pin(self.connect_chatgpt(app, spoken)).await,
            ConnectionSource::PortOs => self.connect_portos(app).await,
        }
    }

    /// Port OS signs in through its own grant owner, as Settings' link does:
    /// the screen shows its code and QR code, and the owner admits the grant.
    async fn connect_portos(&mut self, app: &mut impl AppServer) -> ToolResult {
        let Some(grant) = self.portos.clone() else {
            return refused("Port OS is not set up on this Echo.");
        };
        if grant.link_status() == LinkStatusV1::Linked {
            return said("Port OS is already connected.");
        }
        match grant.start_screen_operation(Operation::Link) {
            Ok(()) => {
                // Port OS's code replaces a phone sign-in still waiting.
                if self.abandon(app, "replaced").await.is_some() {
                    self.show(None, None);
                }
                let name = portos_name(&self.base).unwrap_or("portos").to_owned();
                self.record("connection.connect", json!({"name": name, "source": "portos"}));
                said(
                    "The Port OS code is on the Echo's screen. Scan its QR code with a phone, or open the address \
                     shown and type the code, then approve the Echo in Port OS.",
                )
            }
            Err(StartError::Busy) => said("Port OS is already linking or unlinking. Try again when that finishes."),
            Err(StartError::Closed) => refused("Linking Port OS could not start."),
        }
    }

    pub(super) async fn connect_device(
        &mut self,
        app: &mut impl AppServer,
        spoken: &str,
        url: Option<&str>,
    ) -> ToolResult {
        match self.target(spoken, url, None, None) {
            Ok(entry) => self.connect_entry(app, entry).await,
            Err(text) => refused(text),
        }
    }

    /// Start whatever this entry needs from the phone: its own sign-in page, or
    /// the one-time page for its key or app.
    pub(super) async fn connect_entry(&mut self, app: &mut impl AppServer, entry: SettingsConnection) -> ToolResult {
        let display = self.display(&entry.name);
        let way = self.way(&entry);
        if let Some(attempt) = &self.pending
            && attempt.name == entry.name
            && attempt.serves(way)
            && let Some(qr) = attempt.device_qr()
        {
            self.show(Some(qr), None);
            return self.status();
        }
        if way == Way::Later {
            return refused(format!(
                "{display}'s app is saved. Connect it again after this conversation ends."
            ));
        }
        if self.with_entry(&entry).and_then(|list| self.candidate(list)).is_err() {
            return refused(format!("{display} could not be saved."));
        }
        if self
            .board
            .busy(self.pending.as_ref().map(|attempt| attempt.id.as_str()))
        {
            return refused("Another sign-in is waiting for a phone. Finish or cancel that one first.");
        }
        let Ok(address) = (self.options.address)() else {
            return refused(
                "The Echo is not on Wi-Fi, so a phone cannot finish signing in. Connect the Echo to Wi-Fi first.",
            );
        };
        // The new QR code replaces the old one; a refusal clears it.
        let replaced = self.abandon(app, "replaced").await.is_some();
        let started = match way {
            Way::Page(ask) => self
                .open_page(app, entry, ask, &address)
                .await
                .map_err(|_| Failure::Start),
            Way::Signin | Way::Later => self.begin(app, &entry, &address).await,
        };
        if let Err(failure) = started {
            if replaced {
                self.show(None, None);
            }
            return refused(failure.sentence(&display));
        }
        let task = match way {
            Way::Page(Ask::Key) => format!("paste your {display} key"),
            Way::Page(_) => format!("paste the client id and secret of your own {display} app"),
            Way::Signin | Way::Later => "sign in".to_owned(),
        };
        let minutes = self.pending.as_ref().map_or(1, Attempt::minutes);
        said(format!(
            "The QR code for {display} is on the Echo's screen. Scan it with a phone on the same Wi-Fi and {task} \
             there. The phone warns once about the Echo's certificate: tap Advanced, then Proceed. The code \
             lasts {minutes} minute{}.",
            if minutes == 1 { "" } else { "s" }
        ))
    }

    /// Save the entry, clear a stored registration, point the app server at
    /// the phone's callback and start the login.
    async fn begin(
        &mut self,
        app: &mut impl AppServer,
        entry: &SettingsConnection,
        address: &str,
    ) -> Result<(), Failure> {
        let name = entry.name.as_str();
        self.save_entry(entry).map_err(|_| Failure::Save)?;
        let back = self.way_back(entry, address).await.ok_or(Failure::Name)?;
        // A stored registration names the old redirect; register again (design section 6).
        let cleared = self
            .codex_home()
            .map_or(Ok(0), |home| credentials::remove_server_tokens(&home, name));
        cleared.map_err(|_| Failure::Start)?;
        self.board.unobserve(name);
        self.render(app, back.callback.as_ref())
            .await
            .map_err(|_| Failure::Start)?;
        if self.start_login(app, name, back, address).await.is_err() {
            let _ = self.render(app, None).await;
            return Err(Failure::Start);
        }
        Ok(())
    }

    /// The saved name for a device-side connect, or why it is refused.
    pub(super) fn device_name(&self, spoken: &str, url: Option<&str>) -> Result<String, &'static str> {
        let Some(url) = url else {
            return self.resolve(spoken).ok_or("That service is not one the Echo knows.");
        };
        let spoken = normal(spoken);
        let name = spoken.replace([' ', '-'], "_");
        if validate_connection_name(&name, portos_name(&self.base)).is_err() {
            return Err("That name cannot be used. Use a short name of lower-case letters, digits or underscores.");
        }
        if connection_catalog()
            .iter()
            .any(|entry| entry.name == name || means(entry, &spoken))
        {
            return Err("The Echo already knows that service. Connect it by name, without an address.");
        }
        if validate_connection_url(url).is_err() {
            return Err("That address is not accepted. It has to be an https address.");
        }
        Ok(name)
    }

    /// The saved list with this entry; approval is kept. The way in is written
    /// only when it is not the service's default.
    fn with_entry(&self, entry: &SettingsConnection) -> Result<Vec<SettingsConnection>, Error> {
        let mut list = self.overlay()?.connections().to_vec();
        // An entry with an address is the user's own server, whatever its name.
        let known = connection_catalog()
            .iter()
            .find(|known| entry.url.is_none() && known.name == entry.name);
        let default = known
            .and_then(|known| known.auth.first().copied())
            .unwrap_or(ConnectionAuth::Oauth);
        let entry = SettingsConnection {
            auth: entry.auth.filter(|auth| *auth != default),
            ..entry.clone()
        };
        match list.iter_mut().find(|saved| saved.name == entry.name) {
            Some(saved) => {
                (saved.url, saved.auth, saved.header) = (entry.url, entry.auth, entry.header);
            }
            None => list.push(entry),
        }
        Ok(list)
    }

    pub(super) fn save_entry(&self, entry: &SettingsConnection) -> Result<bool, Error> {
        self.write_list(self.with_entry(entry)?)
    }

    async fn start_login(
        &mut self,
        app: &mut impl AppServer,
        name: &str,
        back: WayBack,
        address: &str,
    ) -> Result<(), Error> {
        let paste = back
            .callback
            .is_none()
            .then(|| OneTime::new(Ask::Address, &self.display(name)))
            .transpose()?;
        let front = self.open_front(paste.as_ref()).await?.with_name(back.responder);
        app.await_login(Some(name));
        let timeout = (self.options.timeout + CODEX_SLACK).as_secs();
        let reply = app
            .request("mcpServer/oauth/login", json!({"name": name, "timeoutSecs": timeout}))
            .await;
        let url = reply
            .ok()
            .and_then(|reply| reply["authorizationUrl"].as_str().map(String::from));
        let Some((url, redirect)) = url.and_then(|url| Redirect::of(&url).map(|redirect| (url, redirect))) else {
            app.await_login(None);
            front.close().await;
            return Err(Error::Unavailable);
        };
        // A loopback-only service's phone starts on the Echo's page, and comes back to it.
        let url = match &paste {
            Some(page) => {
                page.link(&url);
                format!("https://{address}:{}{}", self.options.phone_port, page.path())
            }
            None => url,
        };
        let waiting = Waiting::Device {
            phone: Self::phone(url, self.options.timeout)?,
            redirect,
            front,
            paste,
        };
        self.wait_for(app, name, waiting, self.options.timeout).await?;
        let mut fields = json!({"name": name, "source": "device", "redirect": back.redirect});
        if let Some(fallback) = back.fallback {
            fields["fallback"] = fallback.into();
        }
        self.record("connection.connect", fields);
        Ok(())
    }

    pub(super) fn phone(url: String, life: Duration) -> Result<Phone, Error> {
        let expires_at_unix = crate::bridge_time::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Unavailable)?
            .saturating_add(life)
            .as_secs();
        Ok(Phone {
            url: Secret::new(url),
            expires_at_unix,
        })
    }

    /// Hold the sign-in, on the screen and on the board. Another owner's
    /// sign-in that came first ends this one.
    pub(super) async fn wait_for(
        &mut self,
        app: &mut impl AppServer,
        name: &str,
        waiting: Waiting,
        life: Duration,
    ) -> Result<(), Error> {
        self.attempts += 1;
        let mut attempt = Attempt {
            id: format!("connect-{}-{:016x}", self.attempts, token()),
            name: name.to_owned(),
            display: self.display(name),
            deadline: Instant::now() + life,
            waiting,
            posted: None,
        };
        attempt.posted = attempt.card().and_then(|card| self.board.post(&attempt.id, card));
        let posted = attempt.posted.is_some();
        let qr = attempt.device_qr();
        self.pending = Some(attempt);
        if !posted {
            self.abandon(app, "replaced").await;
            return Err(Error::Unavailable);
        }
        self.show(qr, None);
        Ok(())
    }

    /// Codex finished the named login: announce it and keep the result.
    pub(crate) async fn login_completed(&mut self, app: &mut impl AppServer, name: &str, success: bool) {
        let device = |attempt: &mut Attempt| attempt.name == name && matches!(attempt.waiting, Waiting::Device { .. });
        let Some(Attempt {
            display,
            waiting: Waiting::Device { front, .. },
            ..
        }) = self.pending.take_if(device)
        else {
            return;
        };
        app.await_login(None);
        let callbacks = front.forwarded();
        front.finish().await;
        self.done(&display, success);
        if !success {
            self.board
                .say(Some(format!("Signing in to {display} did not finish. Try again.")));
        }
        // The callback URL goes with the front; a reload starts the signed-in server.
        let _ = self.render(app, None).await;
        let text = if success {
            format!("{display} is connected.")
        } else {
            format!("Signing in to {display} did not finish.")
        };
        announce(app, &text).await;
        let fields = json!({"name": name, "success": success, "reason": "completed", "callbacks": callbacks});
        self.record("connection.login", fields);
        if success {
            self.saved_to_last_good();
        }
    }

    /// The waiting sign-in reached its deadline, or a `ChatGPT` link is due a check.
    pub(crate) async fn expire(&mut self, app: &mut impl AppServer) {
        let Some(attempt) = &self.pending else {
            return;
        };
        let chatgpt = matches!(attempt.waiting, Waiting::ChatGpt { .. });
        let page = matches!(attempt.waiting, Waiting::Page { .. });
        if attempt.deadline > Instant::now() {
            if chatgpt {
                Box::pin(self.poll_chatgpt(app)).await;
            }
            return;
        }
        if let Some(display) = self.abandon(app, "timeout").await {
            self.done(&display, false);
            let text = if chatgpt {
                format!(
                    "Linking {display} timed out. It has to be linked in ChatGPT with the same account the Echo is signed in with."
                )
            } else if page {
                format!("The page for {display} closed before anything was sent. Connect it again to open a new one.")
            } else {
                format!(
                    "Signing in to {display} timed out. The phone has to be on the same Wi-Fi as the Echo to finish."
                )
            };
            self.board.say(Some(text.clone()));
            announce(app, &text).await;
        }
    }

    /// The `cancel_connect` tool.
    pub(super) async fn cancel(&mut self, app: &mut impl AppServer) -> ToolResult {
        match self.abandon(app, "cancelled").await {
            Some(display) => {
                self.show(None, None);
                said(format!("The sign-in for {display} is cancelled."))
            }
            None => said("No sign-in is waiting."),
        }
    }

    /// The screen's cancel; another attempt's id is stale and ignored.
    pub(crate) async fn cancel_from_screen(&mut self, app: &mut impl AppServer, attempt_id: &str) {
        if self.pending.as_ref().is_some_and(|attempt| attempt.id == attempt_id) {
            self.abandon(app, "cancelled").await;
            self.show(None, None);
        }
    }

    /// The call is ending: nothing may wait for a phone without it.
    pub(crate) async fn end(&mut self, app: &mut impl AppServer) {
        if self.abandon(app, "ended").await.is_some() {
            self.show(None, None);
        }
    }

    /// End the waiting sign-in, if any, and return its display name. The
    /// caller decides what the screen shows next.
    pub(super) async fn abandon(&mut self, app: &mut impl AppServer, reason: &str) -> Option<String> {
        let attempt = self.pending.take()?;
        let fields = match attempt.waiting {
            Waiting::Page { front, .. } => {
                front.close().await;
                json!({"name": attempt.name, "success": false, "reason": reason, "source": "page"})
            }
            Waiting::Device { redirect, front, .. } => {
                app.await_login(None);
                redirect.cancel(self.options.codex_port).await;
                let callbacks = front.forwarded();
                front.close().await;
                let _ = self.render(app, None).await;
                json!({"name": attempt.name, "success": false, "reason": reason, "callbacks": callbacks})
            }
            Waiting::ChatGpt { .. } => {
                json!({"name": attempt.name, "success": false, "reason": reason, "source": "chatgpt"})
            }
        };
        self.record("connection.login", fields);
        Some(attempt.display)
    }

    pub(super) fn done(&self, display: &str, connected: bool) {
        let state = UiState::ConnectDone {
            service: display.to_owned(),
            connected,
            muted: false,
        };
        self.show(Some(state), Some(Instant::now() + DONE_SHOWN));
    }

    pub(super) fn show(&self, state: Option<UiState>, until: Option<Instant>) {
        if let Some(presentation) = &self.presentation {
            let _ = presentation.connect(state, until);
        }
    }
}

/// Tell the voice, as the screen's actions do, so it can say so. Without a
/// conversation there is nobody to tell.
pub(super) async fn announce(app: &mut impl AppServer, text: &str) {
    if app.thread().is_empty() {
        return;
    }
    let params = json!({"threadId": app.thread(), "role": "user", "text": text});
    let _ = app.request("thread/realtime/appendText", params).await;
}
