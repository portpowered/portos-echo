//! `ChatGPT` connectors (MCP connections plan, Task 11). With `ChatGPT`
//! sign-in the Echo's Codex reaches the connectors linked to that account
//! (`codex_apps`). Linking one happens in `ChatGPT`: the screen shows the
//! connector's install link as a QR code, and the owner checks `app/list`
//! until the account has it, then refreshes the call's tools. The Echo keeps
//! only its own settings per connector (on or off, approval) in the overlay,
//! keyed by app id. Install links go to the screen only: tool text and trace
//! rows carry ids, names and states.
use super::{
    CURATED_APPS,
    login::announce,
    owner::{AppServer, Connections, list_row, normal},
    signin::attempt::{Attempt, Waiting, token},
    tools::{refused, said},
};
use crate::Error;
use echo_agent_api::ToolResult;
use echo_codex::codex_connections::app_namespace;
use echo_config::{ChatGptApp, EntrySource, LiveMode, SettingsConnection};
use echo_screen_contract::UiState;
use serde_json::{Value, json};
use std::time::UNIX_EPOCH;
use tokio::time::Instant;

/// At most this many `app/list` pages are read.
const PAGES: usize = 8;

/// One connector of `ChatGPT`'s directory. No `Debug`: the install link
/// never reaches a log.
pub(super) struct Listed {
    id: String,
    name: String,
    install_url: Option<String>,
    accessible: bool,
    enabled: bool,
}

impl Connections {
    pub(super) fn chatgpt_signed_in(&self) -> bool {
        self.base.live.mode == LiveMode::Chatgpt
    }

    /// The Echo's saved settings for the connector a spoken name means.
    pub(super) fn saved_chatgpt(&self, spoken: &str) -> Option<ChatGptApp> {
        let apps = self.base.saved_chatgpt_apps().unwrap_or_default();
        let name = normal(spoken);
        let slug = app_namespace(spoken);
        apps.iter()
            .find(|app| app.display_name.to_lowercase() == name)
            .or_else(|| apps.iter().find(|app| app_namespace(&app.display_name) == slug))
            .or_else(|| apps.iter().find(|app| app.id == spoken.trim()))
            .cloned()
    }

    /// Link a `ChatGPT` connector, or turn a linked one back on here. A name
    /// `ChatGPT` does not have may still be a device catalog service.
    pub(super) async fn connect_chatgpt(&mut self, app: &mut impl AppServer, spoken: &str) -> ToolResult {
        if !self.chatgpt_signed_in() {
            return refused(
                "Connecting a service through ChatGPT needs the Echo signed in with ChatGPT. A service with its own \
                 MCP server can be connected by its address.",
            );
        }
        let listed = directory(app, true).await;
        let Some(entry) = listed.as_ref().ok().and_then(|listed| find(listed, spoken)) else {
            if self.resolve(spoken).is_some() {
                return Box::pin(self.connect_device(app, spoken, None)).await;
            }
            return refused(match listed {
                Ok(_) => "ChatGPT has no connector by that name.",
                Err(_) => "ChatGPT's connectors could not be read. Try again in a moment.",
            });
        };
        let (id, display) = (entry.id.clone(), entry.name.clone());
        if entry.accessible {
            let was_off = !entry.enabled || self.saved_chatgpt(&id).is_some_and(|saved| !saved.enabled);
            return Box::pin(self.keep_linked(app, &id, &display, was_off)).await;
        }
        let Some(url) = entry.install_url.clone().filter(|url| url.starts_with("https://")) else {
            return refused(format!("ChatGPT gives no link for {display}."));
        };
        Box::pin(self.begin_link(app, id, display, url)).await
    }

    /// A connector the account already has: keep it, on, here.
    async fn keep_linked(&mut self, app: &mut impl AppServer, id: &str, display: &str, was_off: bool) -> ToolResult {
        if self.save_chatgpt(id, display, None).is_err() || self.render(app, None).await.is_err() {
            return refused(format!("{display} could not be saved."));
        }
        refresh(app, id).await;
        self.record(
            "connection.connect",
            json!({"name": id, "source": "chatgpt", "linked": true}),
        );
        self.saved_to_last_good();
        said(if was_off {
            format!("{display} is on again.")
        } else {
            format!("{display} is already connected through ChatGPT.")
        })
    }

    /// Show the connector's install link and wait for the account to have it.
    async fn begin_link(&mut self, app: &mut impl AppServer, id: String, display: String, url: String) -> ToolResult {
        let replaced = self.abandon(app, "replaced").await.is_some();
        let Ok(expires) = crate::bridge_time::now().duration_since(UNIX_EPOCH) else {
            if replaced {
                self.show(None, None);
            }
            return refused(format!("Linking {display} could not start."));
        };
        self.attempts += 1;
        let attempt_id = format!("connect-{}-{:016x}", self.attempts, token());
        self.show(
            Some(UiState::Connect {
                attempt_id: attempt_id.clone(),
                service: display.clone(),
                authorization_url: url,
                expires_at_unix: expires.saturating_add(self.options.timeout).as_secs(),
                muted: false,
            }),
            None,
        );
        self.record("connection.connect", json!({"name": id, "source": "chatgpt"}));
        let now = Instant::now();
        self.pending = Some(Attempt {
            id: attempt_id,
            name: id,
            display: display.clone(),
            deadline: now + self.options.timeout,
            waiting: Waiting::ChatGpt {
                next_poll: now + self.options.poll,
            },
            posted: None,
        });
        let minutes = self.options.timeout.as_secs().div_ceil(60).max(1);
        said(format!(
            "The QR code for {display} is on the Echo's screen. Scan it with a phone signed in to ChatGPT with the \
             same account as the Echo, and connect {display} there. The code lasts {minutes} minute{}.",
            if minutes == 1 { "" } else { "s" }
        ))
    }

    /// Check whether the waiting connector is linked now; if so keep it,
    /// refresh the call's tools and say so.
    pub(super) async fn poll_chatgpt(&mut self, app: &mut impl AppServer) {
        let Some(Attempt {
            name: id,
            waiting: Waiting::ChatGpt { .. },
            ..
        }) = &self.pending
        else {
            return;
        };
        let id = id.clone();
        let linked = directory(app, true)
            .await
            .is_ok_and(|listed| listed.iter().any(|entry| entry.id == id && entry.accessible));
        if !linked {
            if let Some(Attempt {
                waiting: Waiting::ChatGpt { next_poll },
                ..
            }) = &mut self.pending
            {
                *next_poll = Instant::now() + self.options.poll;
            }
            return;
        }
        let Some(attempt) = self.pending.take() else {
            return;
        };
        let display = attempt.display;
        let saved = self.save_chatgpt(&id, &display, None).is_ok() && self.render(app, None).await.is_ok();
        if let Some(runtime) = refresh(app, &id).await.filter(|runtime| *runtime != display) {
            let _ = self.save_chatgpt(&id, &runtime, None);
        }
        self.done(&display, true);
        announce(app, &format!("{display} is connected.")).await;
        let fields = json!({"name": id, "success": true, "reason": "completed", "source": "chatgpt", "saved": saved});
        self.record("connection.login", fields);
        self.saved_to_last_good();
    }

    /// Turn a `ChatGPT` connector off on the Echo. Unlinking it is the
    /// account's business, in `ChatGPT`.
    pub(super) async fn disconnect_chatgpt(&mut self, app: &mut impl AppServer, spoken: &str) -> ToolResult {
        let known = match self.saved_chatgpt(spoken) {
            Some(saved) => Some((saved.id, saved.display_name)),
            None if self.chatgpt_signed_in() => directory(app, false)
                .await
                .ok()
                .and_then(|listed| find(&listed, spoken).map(|entry| (entry.id.clone(), entry.name.clone()))),
            None => None,
        };
        let Some((id, display)) = known else {
            return refused("That service is not connected.");
        };
        if self.pending.as_ref().is_some_and(|attempt| attempt.name == id) {
            self.abandon(app, "disconnect").await;
            self.show(None, None);
        }
        if self.save_chatgpt(&id, &display, Some(false)).is_err() || self.render(app, None).await.is_err() {
            return refused(format!("{display} could not be turned off."));
        }
        self.record("connection.disconnect", json!({"name": id, "source": "chatgpt"}));
        self.saved_to_last_good();
        said(format!(
            "{display} is off on the Echo. It stays linked to your ChatGPT account until you remove it in ChatGPT's \
             settings."
        ))
    }

    /// The `ChatGPT` rows of `list_connections`: linked, off and waiting
    /// connectors and the curated ones, with a count of the rest.
    pub(super) async fn chatgpt_rows(&self, app: &mut impl AppServer, entries: &mut Vec<Value>) -> usize {
        if !self.chatgpt_signed_in() {
            return 0;
        }
        let Ok(listed) = directory(app, false).await else {
            return 0;
        };
        let saved = self.base.saved_chatgpt_apps().unwrap_or_default();
        let pending = self.pending.as_ref().map(|attempt| attempt.name.as_str());
        let mut more = 0;
        for entry in &listed {
            let off = !entry.enabled || saved.iter().any(|app| app.id == entry.id && !app.enabled);
            let state = if pending == Some(entry.id.as_str()) {
                "connecting"
            } else if entry.accessible && off {
                "off"
            } else if entry.accessible {
                "connected"
            } else if CURATED_APPS.contains(&entry.name.as_str()) {
                "available"
            } else {
                more += 1;
                continue;
            };
            entries.push(list_row(&entry.name, &entry.name, "chatgpt", state));
        }
        more
    }

    /// Add or update a connector's overlay entry; approval is kept.
    fn save_chatgpt(&self, id: &str, display: &str, enabled: Option<bool>) -> Result<bool, Error> {
        let mut list = self.overlay()?.connections().to_vec();
        match list.iter_mut().find(|entry| entry.is_chatgpt() && entry.name == id) {
            Some(entry) => {
                entry.display_name = Some(display.to_owned());
                entry.enabled = enabled;
            }
            None => list.push(SettingsConnection {
                name: id.to_owned(),
                source: Some(EntrySource::Chatgpt),
                display_name: Some(display.to_owned()),
                enabled,
                ..Default::default()
            }),
        }
        self.write_list(list)
    }
}

/// `ChatGPT`'s directory with each connector's link state, `force` asking
/// Codex to fetch it again rather than answer from its cache.
pub(super) async fn directory(app: &mut impl AppServer, force: bool) -> Result<Vec<Listed>, Error> {
    let mut listed = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..PAGES {
        let mut params = json!({"forceRefetch": force});
        if let Some(cursor) = &cursor {
            params["cursor"] = json!(cursor);
        }
        let page = app.request("app/list", params).await?;
        listed.extend(page["data"].as_array().into_iter().flatten().filter_map(|app| {
            Some(Listed {
                id: app["id"].as_str()?.to_owned(),
                name: app["name"].as_str()?.to_owned(),
                install_url: app["installUrl"].as_str().map(String::from),
                accessible: app["isAccessible"] == true,
                enabled: app["isEnabled"] != false,
            })
        }));
        match page["nextCursor"].as_str() {
            Some(next) if !next.is_empty() => cursor = Some(next.to_owned()),
            _ => break,
        }
    }
    Ok(listed)
}

/// The connector a spoken name means: its name, then its name's slug, then its id.
fn find<'a>(listed: &'a [Listed], spoken: &str) -> Option<&'a Listed> {
    let name = normal(spoken);
    listed
        .iter()
        .find(|entry| entry.name.to_lowercase() == name)
        .or_else(|| {
            listed
                .iter()
                .find(|entry| app_namespace(&entry.name) == app_namespace(spoken))
        })
        .or_else(|| listed.iter().find(|entry| entry.id == spoken.trim()))
}

/// Refresh the call's connector tools and return the connector's runtime name.
async fn refresh(app: &mut impl AppServer, id: &str) -> Option<String> {
    let params = json!({"threadId": app.thread(), "forceRefresh": true});
    let reply = app.request("app/installed", params).await.ok()?;
    let installed = reply["apps"].as_array()?.iter().find(|app| app["id"] == id)?;
    installed["runtimeName"].as_str().map(String::from)
}
