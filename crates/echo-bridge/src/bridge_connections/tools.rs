//! The six runner tools for connections (design section 4.4). Only their
//! names, schemas and the parsed request live here; the call's tool session
//! answers them, because only the call owns the app server's IO.
use echo_agent_api::{ToolResult, ToolSpec};
use serde_json::{Value, json};
use tokio::sync::oneshot;

pub(crate) const LIST: &str = "list_connections";
pub(crate) const CONNECT: &str = "connect_service";
pub(crate) const STATUS: &str = "connect_status";
pub(crate) const CANCEL: &str = "cancel_connect";
pub(crate) const DISCONNECT: &str = "disconnect_service";
pub(crate) const APPROVAL: &str = "set_connection_approval";

/// Every connection tool name; the runner catalog reserves them.
pub(crate) const NAMES: [&str; 6] = [LIST, CONNECT, STATUS, CANCEL, DISCONNECT, APPROVAL];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConnectionTool {
    List,
    Connect,
    Status,
    Cancel,
    Disconnect,
    Approval,
}

impl ConnectionTool {
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            LIST => Self::List,
            CONNECT => Self::Connect,
            STATUS => Self::Status,
            CANCEL => Self::Cancel,
            DISCONNECT => Self::Disconnect,
            APPROVAL => Self::Approval,
            _ => return None,
        })
    }
}

/// One connection tool call, answered by the call's tool session.
pub(crate) struct ConnectionRequest {
    pub(crate) tool: ConnectionTool,
    pub(crate) args: Value,
    pub(crate) reply: oneshot::Sender<ToolResult>,
}

/// Where a connection is made. The device signs in through the phone and the
/// Echo's callback front; `ChatGPT` connectors are linked in `ChatGPT`; Port
/// OS is filled in by a later task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConnectionSource {
    ChatGpt,
    Device,
    PortOs,
}

/// The schemas the runner sees, after the discovered MCP tools.
pub(crate) fn specs() -> Vec<ToolSpec> {
    let empty = json!({"type":"object","properties":{},"additionalProperties":false});
    let name = json!({"type":"string","minLength":1,"maxLength":64,
        "description":"The service's name, as the user said it, e.g. notion."});
    vec![
        spec(
            LIST,
            "List the services the Echo can connect to and those already connected, each with its source \
             (catalog, user or chatgpt) and state (available, connecting, connected, off, needs_sign_in or error).",
            empty.clone(),
        ),
        spec(
            CONNECT,
            "Connect a service so its tools reach you. Shows a QR code on the Echo's screen for the user to scan \
             with a phone: a ChatGPT connector is linked there in ChatGPT, any other service signs in on the \
             same Wi-Fi. Give url only for a service's MCP server address that the user names.",
            json!({"type":"object","properties":{"name":name,"url":{"type":"string","minLength":1,"maxLength":512}},
                "required":["name"],"additionalProperties":false}),
        ),
        spec(
            STATUS,
            "Say whether a sign-in is waiting for the phone, and how long it has left.",
            empty.clone(),
        ),
        spec(
            CANCEL,
            "Cancel the sign-in that is waiting and clear its QR code.",
            empty,
        ),
        spec(
            DISCONNECT,
            "Disconnect a service: remove it and forget its sign-in. A ChatGPT connector is turned off on the \
             Echo and stays linked in ChatGPT.",
            json!({"type":"object","properties":{"name":name},"required":["name"],"additionalProperties":false}),
        ),
        spec(
            APPROVAL,
            "Set whether a connected service may change things: approve lets its tools run, read_only refuses \
             its write tools.",
            json!({"type":"object","properties":{"name":name,"mode":{"type":"string","enum":["approve","read_only"]}},
                "required":["name","mode"],"additionalProperties":false}),
        ),
    ]
}

fn spec(name: &str, description: &str, input_schema: Value) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: description.into(),
        input_schema,
    }
}

/// A short answer for the runner to speak from.
pub(crate) fn said(text: impl Into<String>) -> ToolResult {
    ToolResult {
        content: json!({"text": text.into()}),
        is_error: false,
    }
}

/// A refusal the runner can still explain.
pub(crate) fn refused(text: impl Into<String>) -> ToolResult {
    ToolResult {
        content: json!({"text": text.into()}),
        is_error: true,
    }
}
