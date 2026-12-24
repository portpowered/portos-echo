//! How a device-side service signs in, and what the phone or the Settings page
//! types in for it: a key, an own app's id and secret, or the address a
//! loopback-only sign-in ended on.
use super::{
    super::{
        callback_front::{CallbackFront, LAST_PAGE},
        config_edits, credentials,
        fixed_name::Callback,
        login::announce,
        owner::{AppServer, Connections},
    },
    attempt::{Event, Waiting},
    keys::Stored,
    one_time::{Answer, Ask, OneTime, Submission},
};
use crate::Error;
use echo_config::{ConnectionAuth, SettingsConnection};
use serde_json::json;
use std::time::Duration;

/// How long a one-time page may stay open.
const PAGE_LIFE: Duration = Duration::from_mins(5);

/// What connecting an entry needs first.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way {
    /// Codex's login on the phone.
    Signin,
    /// The one-time page for its key or app.
    Page(Ask),
    /// Its app is stored, but Codex sees it only after the next restart.
    Later,
}

impl Connections {
    /// The entry a connect means: a catalog service, a saved one, or a new one
    /// by address. Its `auth` is always set.
    pub(crate) fn target(
        &self,
        spoken: &str,
        url: Option<&str>,
        auth: Option<ConnectionAuth>,
        header: Option<String>,
    ) -> Result<SettingsConnection, &'static str> {
        let name = self.device_name(spoken, url)?;
        let saved = self.entry(&name).unwrap_or_default();
        let known = self.offered().into_iter().find(|entry| entry.name == name);
        let auth = auth
            .or(saved.auth)
            .or_else(|| known.and_then(|known| known.auth.first().copied()))
            .unwrap_or(ConnectionAuth::Oauth);
        if known.is_some_and(|known| !known.auth.contains(&auth)) {
            return Err("That service does not sign in that way.");
        }
        if header.is_some() && (known.is_some() || auth != ConnectionAuth::Key) {
            return Err("Only a key for a service added by address takes a header.");
        }
        let keep_header = known.is_none() && auth == ConnectionAuth::Key && url.is_none();
        Ok(SettingsConnection {
            name,
            url: url.map(String::from).or(saved.url),
            auth: Some(auth),
            header: header.or(saved.header.filter(|_| keep_header)),
            approval: saved.approval,
            ..Default::default()
        })
    }

    /// The overlay's own entry for a device-side connection.
    fn entry(&self, name: &str) -> Option<SettingsConnection> {
        let overlay = self.overlay().ok()?;
        let entry = |entry: &&SettingsConnection| !entry.is_chatgpt() && entry.name == name;
        overlay.connections().iter().find(entry).cloned()
    }

    pub(crate) fn way(&self, entry: &SettingsConnection) -> Way {
        match entry.auth {
            Some(ConnectionAuth::Key) => Way::Page(Ask::Key),
            Some(ConnectionAuth::OwnApp) => match self.keys.read(&entry.name, ConnectionAuth::OwnApp) {
                None => Way::Page(Ask::App),
                Some(app) if self.keys.applied(&entry.name, &app) => Way::Signin,
                Some(_) => Way::Later,
            },
            _ => Way::Signin,
        }
    }

    /// Open the one-time page for the entry's key or app and wait for it.
    pub(crate) async fn open_page(
        &mut self,
        app: &mut impl AppServer,
        entry: SettingsConnection,
        ask: Ask,
        address: &str,
    ) -> Result<(), Error> {
        let page = OneTime::new(ask, &self.display(&entry.name))?;
        let service = self.offered().into_iter().find(|service| service.name == entry.name);
        if let Some(setup) = service.and_then(|service| service.setup_url.as_deref()) {
            page.link(setup);
        }
        if let Some(redirect) = self.registered(&entry).filter(|_| ask == Ask::App) {
            page.register(redirect);
        }
        let life = self.options.timeout.min(PAGE_LIFE);
        let url = format!("https://{address}:{}{}", self.options.phone_port, page.path());
        let phone = Self::phone(url, life)?;
        let front = self.open_front(Some(&page)).await?;
        let name = entry.name.clone();
        let waiting = Waiting::Page {
            phone,
            entry,
            front,
            page,
        };
        self.wait_for(app, &name, waiting, life).await?;
        let input = if ask == Ask::Key { "key" } else { "app" };
        self.record(
            "connection.connect",
            json!({"name": name, "source": "device", "input": input}),
        );
        Ok(())
    }

    /// Carry out what the waiting sign-in reported.
    pub(crate) async fn act(&mut self, app: &mut impl AppServer, event: Event) {
        match event {
            Event::Cancelled => {
                self.abandon(app, "cancelled").await;
                self.show(None, None);
            }
            Event::Submitted(submission) => match self.pending.as_ref().map(|attempt| &attempt.waiting) {
                Some(Waiting::Page { entry, .. }) => {
                    let entry = entry.clone();
                    self.typed(app, &entry, submission).await;
                }
                Some(Waiting::Device { redirect, front, .. }) => {
                    let answer = match redirect.target(&submission.fields.address, self.options.codex_port) {
                        Some(target) if front.pass(&target).await => {
                            Answer::Done("Signed in. You can go back to your Echo.")
                        }
                        Some(_) => Answer::Again("The sign-in did not finish. Sign in and copy the address again."),
                        None => Answer::Again(
                            "That is not the address the sign-in ended on. Copy the last page's whole address.",
                        ),
                    };
                    let _ = submission.answer.send(answer);
                }
                _ => (),
            },
        }
    }

    async fn typed(&mut self, app: &mut impl AppServer, entry: &SettingsConnection, submission: Submission) {
        let Submission { fields, answer } = submission;
        let stored = match entry.auth {
            Some(ConnectionAuth::Key) => Stored::key(&fields.key),
            _ => Stored::app(&fields.client_id, &fields.client_secret),
        };
        let Some(stored) = stored else {
            let _ = answer.send(Answer::Again(
                "That does not look complete. Paste it again, without spaces inside it.",
            ));
            return;
        };
        if self.store(app, entry, &stored).await.is_err() {
            let _ = answer.send(Answer::Again("The Echo could not save it. Try again."));
            return;
        }
        let _ = answer.send(Answer::Done("Saved. You can go back to your Echo."));
        let display = self.display(&entry.name);
        self.close_page(LAST_PAGE).await;
        self.done(&display, true);
        let text = format!("What {display} needs is saved. It takes effect after this conversation ends.");
        announce(app, &text).await;
    }

    /// End a waiting one-time page whose input has arrived, `grace` after it.
    pub(crate) async fn close_page(&mut self, grace: Duration) {
        let page = |waiting: &Waiting| matches!(waiting, Waiting::Page { .. });
        if let Some(attempt) = self.pending.take_if(|attempt| page(&attempt.waiting))
            && let Waiting::Page { front, .. } = attempt.waiting
        {
            front.stop(grace).await;
        }
    }

    /// Keep a key or an own app with its entry. Codex sees it after the restart
    /// that the changed secret asks for.
    pub(crate) async fn store(
        &mut self,
        app: &mut impl AppServer,
        entry: &SettingsConnection,
        stored: &Stored,
    ) -> Result<(), Error> {
        self.save_entry(entry)?;
        self.keys.save(&entry.name, stored)?;
        // Tokens belong to the way in, or the app, that this replaces.
        if let Some(home) = self.codex_home() {
            credentials::remove_server_tokens(&home, &entry.name).map_err(|_| Error::Unavailable)?;
        }
        let _ = self.render(app, None).await;
        self.board.unobserve(&entry.name);
        if !self.keys.applied(&entry.name, stored) {
            self.board.secrets_changed();
        }
        let kind = if stored.auth() == ConnectionAuth::Key {
            "key"
        } else {
            "app"
        };
        self.record("connection.key", json!({"name": entry.name, "kind": kind}));
        self.saved_to_last_good();
        Ok(())
    }

    /// Delete a removed connection's key and app, in the last-good copies too.
    pub(crate) fn forget_secret(&self, name: &str) -> Result<(), Error> {
        if !self.keys.holds(name) {
            return Ok(());
        }
        self.keys.remove(name)?;
        crate::bridge_state::forget(crate::bridge_state::Item::ConnectionKeys);
        self.board.secrets_changed();
        Ok(())
    }

    /// The saved entry's service takes only its own loopback redirect: Google's
    /// desktop clients refuse every address but `http://127.0.0.1`.
    pub(crate) fn loopback_only(&self, name: &str) -> bool {
        self.saved()
            .iter()
            .find(|connection| connection.name == name)
            .is_some_and(|connection| {
                connection.auth == ConnectionAuth::OwnApp
                    && reqwest::Url::parse(&connection.url).is_ok_and(|url| {
                        url.host_str()
                            .is_some_and(|host| host == "googleapis.com" || host.ends_with(".googleapis.com"))
                    })
            })
    }

    pub(crate) async fn open_front(&self, page: Option<&OneTime>) -> Result<CallbackFront, Error> {
        let cert = super::super::connect_tls::load_or_create_cert(&self.private)?;
        let bind = std::net::SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, self.options.phone_port));
        let front = CallbackFront::open(&cert, bind, self.options.codex_port, page.map(OneTime::page)).await?;
        if let Some(fronts) = &self.options.fronts {
            let _ = fronts.send(front.watch());
        }
        Ok(front)
    }

    /// The saved list as the app server's config, with this owner's secrets.
    pub(crate) fn edits(&self, callback: Option<&Callback>) -> serde_json::Value {
        config_edits::edits(&self.base, callback, self.options.codex_port, Some(&self.keys))
    }
}
