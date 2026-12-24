//! Connections: user MCP servers the delegated runner reaches through the app
//! server (design 2026-12-02-mcp-connections.md, plan Task 2). The shipped
//! catalog, the overlay's `[[connections]]` list and the base `[connections]`
//! table. Port OS is never a connection: it stays bridge-owned. The same list
//! keeps the Echo's settings for `ChatGPT` connectors (plan Task 11), keyed by
//! app id with `source = "chatgpt"`.
use crate::{ConfigError, SettingsOverlay, config_decode::Fields, config_validate::http_url};
use std::{collections::BTreeSet, net::IpAddr, sync::OnceLock};

/// The phone-facing callback port. echo-boot owns `CONNECT_CALLBACK_PORT`; echo-bridge pins the two equal.
/// echo-config and echo-boot do not depend on each other, so this mirrors it.
pub const PHONE_PORT: u16 = 8765;
const NAME_MAX: usize = 32;
const URL_MAX: usize = 512;
const HEADER_MAX: usize = 64;
const APP_ID_MAX: usize = 128;
const APP_NAME_MAX: usize = 64;
const CATALOG: &str = include_str!("connections_catalog.toml");

/// Base `[connections]`: where Codex's own OAuth listener binds and how long a
/// sign-in may wait for the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnectionsConfig {
    pub codex_callback_port: u16,
    pub login_timeout_secs: u64,
}

impl Default for ConnectionsConfig {
    fn default() -> Self {
        Self {
            codex_callback_port: 8766,
            login_timeout_secs: 300,
        }
    }
}

/// How a connection's tools are approved. `ReadOnly` refuses write tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    Approve,
    ReadOnly,
}

impl ApprovalMode {
    /// The app server's `default_tools_approval_mode` value.
    #[must_use]
    pub fn codex_mode(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::ReadOnly => "writes",
        }
    }
}

/// How a connection signs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionAuth {
    /// On the phone; the server registers the Echo itself.
    Oauth,
    /// On the phone, with the client id and secret of an app the user made.
    OwnApp,
    /// A static key in a request header.
    Key,
}

/// Where a resolved connection came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionSource {
    Catalog,
    User,
}

/// One shipped connection the user can add by name alone.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogEntry {
    pub name: String,
    pub display_name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub url: String,
    pub client_id: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    pub enabled_tools: Option<Vec<String>>,
    pub approval: ApprovalMode,
    /// The accepted ways in, the preferred one first.
    #[serde(default = "phone_only")]
    pub auth: Vec<ConnectionAuth>,
    /// The header a key goes in; absent is `Authorization: Bearer <key>`.
    pub header: Option<String>,
    /// Where the user makes a key or registers their own app.
    pub setup_url: Option<String>,
    /// Said on the card before the user starts.
    pub notice: Option<String>,
    /// `web/screen/assets/connections/<picture>.svg`; absent is a lettered tile.
    pub picture: Option<String>,
}

fn phone_only() -> Vec<ConnectionAuth> {
    vec![ConnectionAuth::Oauth]
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    entry: Vec<CatalogEntry>,
}

/// The shipped catalog, parsed once from the embedded TOML.
#[must_use]
pub fn connection_catalog() -> &'static [CatalogEntry] {
    static PARSED: OnceLock<Vec<CatalogEntry>> = OnceLock::new();
    // The embedded file is fixed at build time; `catalog_has_notion_with_dcr` pins it.
    PARSED.get_or_init(|| toml::from_str::<Catalog>(CATALOG).map_or_else(|_| Vec::new(), |catalog| catalog.entry))
}

/// Which source an overlay entry belongs to; absent is the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EntrySource {
    /// A device-side MCP server. Written out, it pins a service `ChatGPT`'s
    /// directory also has to the Echo's own sign-in.
    Device,
    /// A `ChatGPT` connector, keyed by its app id.
    Chatgpt,
}

/// One overlay entry. A `url` of `None` means "from the catalog".
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsConnection {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<ApprovalMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<EntrySource>,
    /// A `ChatGPT` connector's name as its tools carry it (Codex's `runtimeName`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// `false` turns a `ChatGPT` connector off on the Echo only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// How a device entry signs in; absent is the catalog's preferred way, or
    /// the phone for a server added by address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<ConnectionAuth>,
    /// The key's header for a server added by address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
}

impl SettingsConnection {
    /// Whether the entry is a `ChatGPT` connector's.
    #[must_use]
    pub fn is_chatgpt(&self) -> bool {
        self.source == Some(EntrySource::Chatgpt)
    }
}

/// The Echo's settings for one `ChatGPT` connector: Codex's `[apps.<id>]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatGptApp {
    pub id: String,
    pub display_name: String,
    pub enabled: bool,
    pub approval: ApprovalMode,
}

/// A connection ready to render into the app server's `mcp_servers`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    pub name: String,
    pub display_name: String,
    pub url: String,
    pub client_id: Option<String>,
    pub scopes: Vec<String>,
    pub enabled_tools: Option<Vec<String>>,
    pub approval: ApprovalMode,
    pub source: ConnectionSource,
    pub auth: ConnectionAuth,
    /// The key's header; `None` is `Authorization: Bearer <key>`.
    pub header: Option<String>,
}

/// Merge the overlay's list with the catalog, in overlay order.
///
/// # Errors
/// A bad or duplicate name, a bad URL, a catalog name given a URL, or a user
/// entry without one. Diagnostics never carry the submitted name or URL.
pub fn resolve_connections(
    overlay: &SettingsOverlay,
    portos_name: Option<&str>,
) -> Result<Vec<Connection>, ConfigError> {
    let mut seen = BTreeSet::new();
    let mut result = Vec::new();
    chatgpt_apps(overlay)?;
    for entry in overlay.connections().iter().filter(|entry| !entry.is_chatgpt()) {
        validate_connection_name(&entry.name, portos_name)?;
        if entry.display_name.is_some() || entry.enabled.is_some() {
            return Err(ConfigError::new(
                "connections.source",
                "field is for chatgpt entries only",
            ));
        }
        if !seen.insert(entry.name.as_str()) {
            return Err(ConfigError::new("connections.name", "duplicate connection name"));
        }
        let catalog = connection_catalog().iter().find(|item| item.name == entry.name);
        result.push(match (catalog, &entry.url) {
            (Some(_), Some(_)) => {
                return Err(ConfigError::new("connections.url", "catalog connection takes no url"));
            }
            (Some(item), None) if entry.header.is_some() || !accepts(item, entry.auth) => {
                return Err(ConfigError::new(
                    "connections.auth",
                    "the catalog service does not take this sign-in",
                ));
            }
            (Some(item), None) => Connection {
                name: item.name.clone(),
                display_name: item.display_name.clone(),
                url: item.url.clone(),
                client_id: item.client_id.clone(),
                scopes: item.scopes.clone(),
                enabled_tools: item.enabled_tools.clone(),
                approval: entry.approval.unwrap_or(item.approval),
                source: ConnectionSource::Catalog,
                auth: entry
                    .auth
                    .or_else(|| item.auth.first().copied())
                    .unwrap_or(ConnectionAuth::Oauth),
                header: item.header.clone(),
            },
            (None, None) => return Err(ConfigError::new("connections.url", "missing required field")),
            (None, Some(url)) => {
                validate_connection_url(url)?;
                let auth = entry.auth.unwrap_or(ConnectionAuth::Oauth);
                validate_header(entry.header.as_deref(), auth)?;
                Connection {
                    name: entry.name.clone(),
                    display_name: entry.name.clone(),
                    url: url.clone(),
                    client_id: None,
                    scopes: Vec::new(),
                    enabled_tools: None,
                    approval: entry.approval.unwrap_or(ApprovalMode::Approve),
                    source: ConnectionSource::User,
                    auth,
                    header: entry.header.clone(),
                }
            }
        });
    }
    Ok(result)
}

fn accepts(item: &CatalogEntry, auth: Option<ConnectionAuth>) -> bool {
    auth.is_none_or(|auth| item.auth.contains(&auth))
}

fn validate_header(header: Option<&str>, auth: ConnectionAuth) -> Result<(), ConfigError> {
    let Some(header) = header else { return Ok(()) };
    let shaped = !header.is_empty()
        && header.len() <= HEADER_MAX
        && header.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    if shaped && auth == ConnectionAuth::Key {
        return Ok(());
    }
    Err(ConfigError::new(
        "connections.header",
        "expected a header name, on a connection that uses a key",
    ))
}

/// The overlay's `ChatGPT` connector entries, in order. The device list
/// (`resolve_connections`) checks these too.
///
/// # Errors
/// A bad or duplicate app id, a missing or bad display name, or a URL.
/// Diagnostics never carry the submitted values.
pub fn chatgpt_apps(overlay: &SettingsOverlay) -> Result<Vec<ChatGptApp>, ConfigError> {
    let mut seen = BTreeSet::new();
    let mut result = Vec::new();
    for entry in overlay.connections().iter().filter(|entry| entry.is_chatgpt()) {
        let id_shaped = !entry.name.is_empty()
            && entry.name.len() <= APP_ID_MAX
            && entry
                .name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
        if !id_shaped {
            return Err(ConfigError::new(
                "connections.name",
                "expected an app id of up to 128 letters, digits, underscores or hyphens",
            ));
        }
        if !seen.insert(entry.name.as_str()) {
            return Err(ConfigError::new("connections.name", "duplicate connection name"));
        }
        if entry.url.is_some() {
            return Err(ConfigError::new("connections.url", "chatgpt connection takes no url"));
        }
        let display_name = entry.display_name.as_deref().unwrap_or_default();
        if display_name.trim().is_empty()
            || display_name.chars().count() > APP_NAME_MAX
            || display_name.chars().any(char::is_control)
        {
            return Err(ConfigError::new(
                "connections.display_name",
                "expected 1 to 64 characters without control characters",
            ));
        }
        result.push(ChatGptApp {
            id: entry.name.clone(),
            display_name: display_name.to_owned(),
            enabled: entry.enabled.unwrap_or(true),
            approval: entry.approval.unwrap_or(ApprovalMode::Approve),
        });
    }
    Ok(result)
}

/// Names are `^[a-z][a-z0-9_]{0,31}$`, and never Port OS's.
///
/// # Errors
/// A fixed diagnostic naming the rule, never the name.
pub fn validate_connection_name(name: &str, portos_name: Option<&str>) -> Result<(), ConfigError> {
    let mut chars = name.chars();
    let shaped = chars.next().is_some_and(|first| first.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && name.len() <= NAME_MAX;
    if !shaped {
        return Err(ConfigError::new(
            "connections.name",
            "expected a lower-case letter, then up to 31 lower-case letters, digits or underscores",
        ));
    }
    if name == "portos" || portos_name == Some(name) {
        return Err(ConfigError::new("connections.name", "reserved for Port OS"));
    }
    Ok(())
}

/// URLs are `https` with a host, or `http` to a loopback address (the T3
/// spoof), with no userinfo or fragment, in at most 512 bytes.
///
/// # Errors
/// A fixed diagnostic naming the rule, never the URL.
pub fn validate_connection_url(url: &str) -> Result<(), ConfigError> {
    if url.len() > URL_MAX {
        return Err(ConfigError::new("connections.url", "exceeds 512 bytes"));
    }
    if !http_url(url) || url.contains('#') {
        return Err(ConfigError::new(
            "connections.url",
            "expected an HTTPS URL without credentials or fragment",
        ));
    }
    if url.starts_with("https://") || url.strip_prefix("http://").is_some_and(loopback) {
        return Ok(());
    }
    Err(ConfigError::new(
        "connections.url",
        "expected https, or http to loopback",
    ))
}

// `rest` already passed `http_url`, so its authority is well formed.
fn loopback(rest: &str) -> bool {
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    let host = match authority.strip_prefix('[') {
        Some(ipv6) => ipv6.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    host.parse::<IpAddr>().is_ok_and(|address| address.is_loopback())
}

pub(super) fn decode(value: Option<toml::de::DeValue<'_>>) -> Result<ConnectionsConfig, ConfigError> {
    let defaults = ConnectionsConfig::default();
    let Some(value) = value else {
        return Ok(defaults);
    };
    let mut fields = Fields::new(value, "connections")?;
    let result = ConnectionsConfig {
        codex_callback_port: fields
            .optional("codex_callback_port")?
            .unwrap_or(defaults.codex_callback_port),
        login_timeout_secs: fields
            .optional("login_timeout_secs")?
            .unwrap_or(defaults.login_timeout_secs),
    };
    fields.finish()?;
    if result.codex_callback_port < 1024 || result.codex_callback_port == PHONE_PORT {
        return Err(ConfigError::new(
            "connections.codex_callback_port",
            "expected 1024..=65535, not the phone-facing port",
        ));
    }
    if !(30..=600).contains(&result.login_timeout_secs) {
        return Err(ConfigError::new(
            "connections.login_timeout_secs",
            "must be within 30..=600",
        ));
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
