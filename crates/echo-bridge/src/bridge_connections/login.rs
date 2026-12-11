//! A device-side sign-in (design 4.2): the saved list gains the server, the
//! app server's config gets the phone's callback URL, the callback front
//! opens, and `mcpServer/oauth/login` returns the URL the screen draws as a QR
//! code. It ends in exactly one `connection.login` trace row: completed by
//! Codex, timed out, cancelled, replaced by another connect, or ended with the
//! call. Codex's own login is ended through its listener, with the denial a
//! browser would bring back for the same `state`.
use super::{
    callback_front::CallbackFront,
    connect_tls::load_or_create_cert,
    credentials,
    owner::{AppServer, Attempt, Connections, Waiting, normal, portos_name},
    tools::{ConnectionSource, refused, said},
};
use crate::{
    Error,
    bridge_mcp::bridge_operations::{Operation, StartError},
};
use echo_agent_api::ToolResult;
use echo_config::{SettingsConnection, connection_catalog, validate_connection_name, validate_connection_url};
use echo_contracts::secret::Secret;
use echo_screen_contract::{UiState, settings_v1::LinkStatusV1};
use serde_json::json;
use std::{
    net::{Ipv4Addr, SocketAddr},
    time::{Duration, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpStream,
    time::Instant,
};

/// How long the outcome stays on screen.
const DONE_SHOWN: Duration = Duration::from_secs(4);
/// Codex's own login outlives the bridge's, so the bridge always ends it first.
const CODEX_SLACK: Duration = Duration::from_secs(30);
const LISTENER_DEADLINE: Duration = Duration::from_secs(2);

/// Why a device-side connect did not start.
enum Failure {
    Save,
    Start,
}

impl Attempt {
    fn device_qr(&self) -> Option<UiState> {
        let Waiting::Device {
            authorization_url,
            expires_at_unix,
            ..
        } = &self.waiting
        else {
            return None;
        };
        Some(UiState::Connect {
            attempt_id: self.id.clone(),
            service: self.display.clone(),
            authorization_url: authorization_url.expose().clone(),
            expires_at_unix: *expires_at_unix,
            muted: false,
        })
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
        let name = match self.device_name(spoken, url) {
            Ok(name) => name,
            Err(text) => return refused(text),
        };
        if let Some(attempt) = &self.pending
            && attempt.name == name
            && let Some(qr) = attempt.device_qr()
        {
            self.show(Some(qr), None);
            return self.status();
        }
        let Ok(address) = (self.options.address)() else {
            return refused(
                "The Echo is not on Wi-Fi, so a phone cannot finish signing in. Connect the Echo to Wi-Fi first.",
            );
        };
        // The new QR code replaces the old one; a refusal clears it.
        let replaced = self.abandon(app, "replaced").await.is_some();
        let display = Self::display(&name);
        if let Err(failure) = self.begin(app, &name, url, &address).await {
            if replaced {
                self.show(None, None);
            }
            return refused(match failure {
                Failure::Save => format!("{display} could not be saved."),
                Failure::Start => format!("Signing in to {display} could not start."),
            });
        }
        let minutes = self.options.timeout.as_secs().div_ceil(60).max(1);
        said(format!(
            "The QR code for {display} is on the Echo's screen. Scan it with a phone on the same Wi-Fi and sign \
             in there. The phone warns once about the Echo's certificate: tap Advanced, then Proceed. The code \
             lasts {minutes} minute{}.",
            if minutes == 1 { "" } else { "s" }
        ))
    }

    /// Save the entry, clear a stored registration, point the app server at
    /// the phone's callback and start the login.
    async fn begin(
        &mut self,
        app: &mut impl AppServer,
        name: &str,
        url: Option<&str>,
        address: &str,
    ) -> Result<(), Failure> {
        self.save_entry(name, url).map_err(|_| Failure::Save)?;
        // A stored registration names the old redirect; register again (design section 6).
        let cleared = self
            .codex_home()
            .map_or(Ok(0), |home| credentials::remove_server_tokens(&home, name));
        cleared.map_err(|_| Failure::Start)?;
        let callback = format!("https://{address}:{}/callback", self.options.phone_port);
        self.render(app, Some(&callback)).await.map_err(|_| Failure::Start)?;
        let display = Self::display(name);
        if self.start_login(app, name, &display).await.is_err() {
            let _ = self.render(app, None).await;
            return Err(Failure::Start);
        }
        Ok(())
    }

    /// The saved name for a device-side connect, or why it is refused.
    fn device_name(&self, spoken: &str, url: Option<&str>) -> Result<String, &'static str> {
        let Some(url) = url else {
            return self.resolve(spoken).ok_or("That service is not one the Echo knows.");
        };
        let name = normal(spoken).replace([' ', '-'], "_");
        if validate_connection_name(&name, portos_name(&self.base)).is_err() {
            return Err("That name cannot be used. Use a short name of lower-case letters, digits or underscores.");
        }
        if connection_catalog().iter().any(|entry| entry.name == name) {
            return Err("The Echo already knows that service. Connect it by name, without an address.");
        }
        if validate_connection_url(url).is_err() {
            return Err("That address is not accepted. It has to be an https address.");
        }
        Ok(name)
    }

    /// Add the entry, or give a known one its new address; approval is kept.
    fn save_entry(&self, name: &str, url: Option<&str>) -> Result<bool, Error> {
        let mut list = self.overlay()?.connections().to_vec();
        match list.iter_mut().find(|entry| entry.name == name) {
            Some(entry) => {
                if url.is_some() {
                    entry.url = url.map(String::from);
                }
            }
            None => list.push(SettingsConnection {
                name: name.to_owned(),
                url: url.map(String::from),
                approval: None,
                ..Default::default()
            }),
        }
        self.write_list(list)
    }

    async fn start_login(&mut self, app: &mut impl AppServer, name: &str, display: &str) -> Result<(), Error> {
        let cert = load_or_create_cert(&self.private)?;
        let bind = SocketAddr::from((Ipv4Addr::UNSPECIFIED, self.options.phone_port));
        let front = CallbackFront::open(&cert, bind, self.options.codex_port).await?;
        if let Some(fronts) = &self.options.fronts {
            let _ = fronts.send(front.watch());
        }
        app.await_login(Some(name));
        let timeout = (self.options.timeout + CODEX_SLACK).as_secs();
        let reply = app
            .request("mcpServer/oauth/login", json!({"name": name, "timeoutSecs": timeout}))
            .await;
        let url = reply
            .ok()
            .and_then(|reply| reply["authorizationUrl"].as_str().map(String::from));
        let Some((url, state)) = url.and_then(|url| query_state(&url).map(|state| (url, state))) else {
            app.await_login(None);
            front.close().await;
            return Err(Error::Unavailable);
        };
        self.attempts += 1;
        let id = format!("connect-{}-{:016x}", self.attempts, token());
        let expires_at_unix = crate::bridge_time::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Unavailable)?
            .saturating_add(self.options.timeout)
            .as_secs();
        let attempt = Attempt {
            id,
            name: name.to_owned(),
            display: display.to_owned(),
            deadline: Instant::now() + self.options.timeout,
            waiting: Waiting::Device {
                authorization_url: Secret::new(url),
                expires_at_unix,
                state,
                front,
            },
        };
        self.show(attempt.device_qr(), None);
        self.record("connection.connect", json!({"name": name, "source": "device"}));
        self.pending = Some(attempt);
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
        front.close().await;
        self.done(&display, success);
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
            } else {
                format!(
                    "Signing in to {display} timed out. The phone has to be on the same Wi-Fi as the Echo to finish."
                )
            };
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
            Waiting::Device { state, front, .. } => {
                app.await_login(None);
                cancel_through_listener(self.options.codex_port, &state).await;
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

/// Tell the voice, as the screen's actions do, so it can say so.
pub(super) async fn announce(app: &mut impl AppServer, text: &str) {
    let params = json!({"threadId": app.thread(), "role": "user", "text": text});
    let _ = app.request("thread/realtime/appendText", params).await;
}

/// The authorization URL's `state`, still percent-encoded as Codex expects it back.
pub(super) fn query_state(url: &str) -> Option<String> {
    let query = url.split_once('?')?.1;
    let query = query.split('#').next().unwrap_or_default();
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix("state="))
        .filter(|state| {
            !state.is_empty()
                && state.len() <= 512
                && state
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-._~%".contains(&byte))
        })
        .map(String::from)
}

/// Give Codex's listener the denial a browser would bring back, so its login ends now.
async fn cancel_through_listener(port: u16, state: &str) {
    let request = format!(
        "GET /callback?error=access_denied&state={state} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    let _ = tokio::time::timeout(LISTENER_DEADLINE, async {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
        stream.write_all(request.as_bytes()).await?;
        let mut answer = [0; 256];
        stream.read(&mut answer).await.map(drop)
    })
    .await;
}

/// `RandomState` seeds from the operating system, so ids differ across processes.
pub(super) fn token() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(0);
    hasher.finish()
}
