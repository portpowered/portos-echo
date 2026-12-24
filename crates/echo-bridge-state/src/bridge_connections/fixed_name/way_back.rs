//! Where a sign-in's phone comes back to: the fixed name for the services that
//! ask for it, the Echo's IP address for the rest and when the name cannot be
//! used, and Codex's own loopback address for Google.
use super::{HOST, Responder};
use crate::bridge_connections::owner::Connections;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use echo_config::{CatalogEntry, ConnectionAuth, SettingsConnection};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use std::{net::SocketAddrV4, time::Duration};

/// The Echo's OAuth client document. Its address is the client id, and it lists
/// the name's callbacks.
const DOCUMENT: &str = "https://auth.portoperatingsystem.com/oauth/clients/echo/client.json"; // lint-rules: allow-literal the public client id
/// How long the document may take before the sign-in goes on without it.
const DOCUMENT_DEADLINE: Duration = Duration::from_secs(3);
const DOCUMENT_BYTES: usize = 64 * 1024;

/// What the fixed name needs from outside the Echo.
#[derive(Clone)]
pub(crate) struct NameOptions {
    pub(crate) group: SocketAddrV4,
    pub(crate) document: String,
}

impl Default for NameOptions {
    fn default() -> Self {
        Self {
            group: echo_boot::firewall::SIGN_IN_NAME_GROUP,
            document: DOCUMENT.to_owned(),
        }
    }
}

/// What the app server's config says about the way back, for one sign-in.
pub(crate) struct Callback {
    pub(crate) url: String,
    /// The client document Codex names to a server that takes one.
    pub(crate) document: Option<String>,
}

/// One sign-in's way back. Dropping it takes the name back too.
pub(crate) struct WayBack {
    /// None: Codex sends its own loopback address.
    pub(crate) callback: Option<Callback>,
    pub(crate) responder: Option<Responder>,
    /// `name`, `address` or `loopback`, for the trace.
    pub(crate) redirect: &'static str,
    /// What the name lacked when the IP address stands in for it.
    pub(crate) fallback: Option<&'static str>,
}

impl Connections {
    /// The way back for this saved entry's sign-in. None: its service knows
    /// only the fixed name, and the Echo cannot answer to that now.
    pub(crate) async fn way_back(&self, entry: &SettingsConnection, address: &str) -> Option<WayBack> {
        let port = self.options.phone_port;
        let by_address = |fallback| WayBack {
            callback: Some(Callback {
                url: format!("https://{address}:{port}/callback"),
                document: None,
            }),
            responder: None,
            redirect: "address",
            fallback,
        };
        if self.loopback_only(&entry.name) {
            return Some(WayBack {
                callback: None,
                responder: None,
                redirect: "loopback",
                fallback: None,
            });
        }
        if self.named(entry).is_none() {
            return Some(by_address(None));
        }
        let registered = self.registered(entry);
        let name = &self.options.name;
        if registered.is_none() && !answers(&name.document).await {
            return Some(by_address(Some("document")));
        }
        let Ok(responder) = Responder::open(name.group, self.options.address.clone()) else {
            return registered.is_none().then(|| by_address(Some("name")));
        };
        let callback = match registered {
            // The user's own app has its own client id, so no document.
            Some(url) => Callback { url, document: None },
            None => Callback {
                url: format!("https://{HOST}:{port}/callback"),
                document: Some(name.document.clone()),
            },
        };
        Some(WayBack {
            callback: Some(callback),
            responder: Some(responder),
            redirect: "name",
            fallback: None,
        })
    }

    /// The address this entry's sign-in uses when it is the user's own app.
    pub(crate) fn registered(&self, entry: &SettingsConnection) -> Option<String> {
        let own_app = entry.auth == Some(ConnectionAuth::OwnApp);
        self.named(entry)
            .filter(|_| own_app)
            .and_then(|service| self.app_redirect(service))
    }

    /// The redirect address the user must register in their own app for this
    /// service, exactly as Codex will send it. It carries Codex's id for the
    /// server already, so Codex sends it unchanged whether or not the server
    /// names itself. None for a service that takes no own app or no fixed name.
    pub(crate) fn app_redirect(&self, service: &CatalogEntry) -> Option<String> {
        if !service.fixed_name || !service.auth.contains(&ConnectionAuth::OwnApp) {
            return None;
        }
        let id = callback_id(&service.url)?;
        Some(format!("https://{HOST}:{}/callback/{id}", self.options.phone_port))
    }

    /// The catalog service this entry means, when it uses the fixed name.
    fn named(&self, entry: &SettingsConnection) -> Option<&'static CatalogEntry> {
        let service = |service: &&CatalogEntry| service.fixed_name && service.name == entry.name;
        self.offered().into_iter().find(service).filter(|_| entry.url.is_none())
    }
}

/// The id Codex adds to a server's callback: the start of the SHA-256 of the
/// server's address (`callback_id_from_server_url` in its `rmcp-client`).
pub(super) fn callback_id(server: &str) -> Option<String> {
    let mut server = reqwest::Url::parse(server).ok()?;
    server.set_fragment(None);
    let digest = Sha256::digest(server.as_str().as_bytes());
    Some(URL_SAFE_NO_PAD.encode(&digest[..9]))
}

/// Whether the client document is there and names itself. Without it a server
/// that takes such documents would refuse the sign-in on the phone.
async fn answers(document: &str) -> bool {
    let read = async {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .ok()?;
        let mut response = client.get(document).send().await.ok()?;
        if response.status() != reqwest::StatusCode::OK {
            return None;
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            body.extend_from_slice(&chunk);
            if body.len() > DOCUMENT_BYTES {
                return None;
            }
        }
        serde_json::from_slice::<Value>(&body).ok()
    };
    let read = tokio::time::timeout(DOCUMENT_DEADLINE, read).await.ok().flatten();
    read.is_some_and(|read| read["client_id"] == document)
}
