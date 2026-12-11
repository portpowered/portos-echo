//! The bridge's own Port OS calls for a camera's upstream session: the
//! route's STUN servers and streams (`endpoint_query`), the session's offer
//! and answer, and its end (`control` on `rtc-session`). Port OS answers in the
//! `content` text as JSON; nothing here is traced.
use crate::bridge_mcp::{Grant, Token};
use crate::bridge_settings::portos_permissions::PortosPermissions;
use echo_agent_api::{ToolError, ToolResult};
use echo_core_api::{OsRng, Rng};
use echo_mcp_client::McpClient;
use echo_media::{Line, Media};
use echo_screen_server::StreamFuture;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

pub(crate) const CONTROL: &str = "control";
pub(crate) const QUERY: &str = "endpoint_query";
const INITIATE: &str = "rtc-session/initiate-session-with-offer";
const DISCONNECT: &str = "rtc-session/disconnect-session";
const INTERFACE: &str = "rtc-session";
/// The session Port OS keeps for one offer; the bridge renews it before then.
pub(crate) const SESSION_SECONDS: u64 = 300;
/// A Port OS error the page may show is at most this long.
const ERROR_MAX: usize = 200;
/// Port OS's MCP deadline for the bridge's own calls; the open has its own, shorter one.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

/// One Port OS tool call; a fake in tests.
pub(crate) trait Portos: Send + Sync {
    fn call<'a>(&'a self, name: &'a str, args: Value) -> StreamFuture<'a, Result<ToolResult, ToolError>>;
}

/// The bridge's Port OS client, held to the same permission ceiling as the runner's calls.
pub(crate) struct PortosClient {
    client: McpClient<Token>,
    grant: Option<Arc<Grant>>,
    permissions: Option<PortosPermissions>,
}

impl PortosClient {
    /// A client for the configured Port OS server; none without one.
    pub(crate) fn open(
        config: &echo_config::BridgeConfig,
        grant: Option<Arc<Grant>>,
        permissions: Option<PortosPermissions>,
    ) -> Option<Self> {
        let server = config.mcp.server.first()?;
        let ca_pem = if server.auth == echo_config::McpAuth::PortosDeviceCode {
            crate::bridge_mcp::Settings::ca_pem(config).ok()?
        } else {
            None
        };
        let token = Token::new(server.clone(), grant.clone());
        let client = McpClient::with_ca(server.clone(), token, REQUEST_TIMEOUT, ca_pem.as_deref()).ok()?;
        Some(Self {
            client,
            grant,
            permissions,
        })
    }
}

impl Portos for PortosClient {
    fn call<'a>(&'a self, name: &'a str, args: Value) -> StreamFuture<'a, Result<ToolResult, ToolError>> {
        Box::pin(async move {
            if let (Some(grant), Some(permissions)) = (&self.grant, &self.permissions)
                && permissions.managed()
            {
                let scopes = grant.granted_scopes().await;
                if !permissions.permits(name, scopes.as_deref()) {
                    return Err(ToolError::Denied);
                }
            }
            self.client.call(name, args).await.map_err(Into::into)
        })
    }
}

/// A random version 4 UUID, for a session id or an idempotency key.
pub(crate) fn uuid() -> Option<String> {
    let mut bytes = [0u8; 16];
    OsRng.fill(&mut bytes).ok()?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = hex::encode(bytes);
    Some(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

pub(crate) fn query(endpoint: &str) -> Value {
    json!({ "endpointId": endpoint, "expand": [INTERFACE] })
}

/// The offer for a new session, in the route's default (single peer) mode.
pub(crate) fn initiate(endpoint: &str, session: &str, sdp: &str, key: &str) -> Value {
    json!({
        "id": endpoint,
        "message": INITIATE,
        "payload": {
            "sessionId": session,
            "sessionDomain": "camera",
            "sessionDuration": SESSION_SECONDS,
            "autoAnswer": false,
            "offer": { "format": "SDP", "value": sdp },
        },
        "waitForResult": true,
        "idempotencyKey": key,
    })
}

pub(crate) fn disconnect(endpoint: &str, session: &str, key: &str) -> Value {
    json!({
        "id": endpoint,
        "message": DISCONNECT,
        "payload": { "sessionId": session },
        "waitForResult": false,
        "idempotencyKey": key,
    })
}

/// The JSON documents of a result's text blocks.
fn documents(result: &ToolResult) -> Vec<Value> {
    result
        .content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| block["text"].as_str())
        .filter_map(|text| serde_json::from_str(text).ok())
        .collect()
}

/// What the route's `rtc-session` configuration offers a live view.
pub(crate) struct Route {
    /// Its public STUN servers' URLs.
    pub(crate) stun: Vec<String>,
    /// Its streams in the route's order: the offer's m-lines.
    pub(crate) lines: Vec<Line>,
}

/// The route's public STUN servers and streams: the endpoint's `rtc-session`
/// configuration, or a route's. `None` when no result names it.
pub(crate) fn route(result: &ToolResult) -> Option<Route> {
    if result.is_error {
        return None;
    }
    for document in documents(result) {
        for endpoint in document["results"].as_array().into_iter().flatten() {
            let routes = endpoint["routes"].as_array().into_iter().flatten();
            let lists = std::iter::once(&endpoint["interfaces"]).chain(routes.map(|route| &route["interfaces"]));
            for interface in lists.filter_map(Value::as_array).flatten() {
                let name = interface["name"].as_str().unwrap_or_default();
                if name == INTERFACE || name.ends_with("/rtc-session") {
                    let configuration = &interface["configuration"];
                    return Some(Route {
                        stun: stun(&configuration["iceServers"]),
                        lines: lines(&configuration["supportedStreams"]),
                    });
                }
            }
        }
    }
    None
}

/// The STUN URLs of the route's ICE servers; TURN needs credentials the
/// bridge does not take.
fn stun(servers: &Value) -> Vec<String> {
    servers
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|server| match &server["urls"] {
            Value::String(url) => vec![url.clone()],
            Value::Array(urls) => urls.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
            _ => Vec::new(),
        })
        .filter(|url| url.starts_with("stun:"))
        .collect()
}

/// The route's streams as offer lines: the bridge receives what the camera
/// sends (`SENDONLY`, `SENDRECV`) and leaves the rest inactive. Video alone
/// when the route lists none.
fn lines(streams: &Value) -> Vec<Line> {
    let lines: Vec<Line> = streams
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|stream| {
            let media = match stream["mediaKind"].as_str()? {
                "VIDEO" => Media::Video,
                "AUDIO" => Media::Audio,
                _ => return None,
            };
            let receive = matches!(stream["direction"].as_str(), Some("SENDONLY" | "SENDRECV"));
            Some(Line { media, receive })
        })
        .collect();
    if lines.is_empty() {
        vec![Line {
            media: Media::Video,
            receive: true,
        }]
    } else {
        lines
    }
}

/// The camera's SDP answer, or Port OS's reason, without ids.
pub(crate) fn answer(result: &ToolResult) -> Result<String, String> {
    let documents = documents(result);
    if !result.is_error {
        let sdp = documents
            .iter()
            .flat_map(|document| document["results"].as_array().into_iter().flatten())
            .find_map(|entry| entry["message"]["body"]["answer"]["value"]["sdp"].as_str())
            .filter(|sdp| !sdp.trim().is_empty());
        if let Some(sdp) = sdp {
            return Ok(sdp.to_owned());
        }
    }
    Err(reason(result, &documents))
}

fn reason(result: &ToolResult, documents: &[Value]) -> String {
    let message = documents.iter().find_map(|document| {
        let entries = document["results"].as_array().into_iter().flatten();
        [&document["message"], &document["error"]["message"]]
            .into_iter()
            .chain(entries.map(|entry| &entry["error"]["message"]))
            .find_map(Value::as_str)
            .map(str::to_owned)
    });
    let text = message.or_else(|| {
        result
            .content
            .as_array()
            .and_then(|blocks| blocks.iter().find_map(|block| block["text"].as_str()))
            .filter(|_| result.is_error)
            .map(str::to_owned)
    });
    scrub(text.as_deref().unwrap_or("The camera did not answer with a live view."))
}

/// Port OS's words without anything that looks like an id, a path or a URL.
pub(crate) fn scrub(text: &str) -> String {
    let words: Vec<&str> = text
        .split_whitespace()
        .map(|word| {
            let bare = word.trim_matches(|c: char| "\"'`()[]{},.;:".contains(c));
            let long = bare.len() >= 16
                && bare.chars().any(|c| c.is_ascii_digit())
                && bare.chars().all(|c| c.is_ascii_alphanumeric() || "-_=".contains(c));
            if bare.contains('/') || bare.contains("://") || long {
                "<id>"
            } else {
                word
            }
        })
        .collect();
    words.join(" ").chars().take(ERROR_MAX).collect()
}
