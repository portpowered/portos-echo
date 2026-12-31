//! The Settings V2 connections: MCP servers the runner reaches, added from the
//! page's catalog or by address. No key, secret or token is ever sent back.
use super::{ConfirmUnlink, SettingsVersionV2, present};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

const NAME_PATTERN: &str = r"^[a-z][a-z0-9_]{0,31}$";
const HEADER_PATTERN: &str = r"^[A-Za-z0-9-]{1,64}$";

/// How a service signs in: on the phone, on the phone with the user's own app,
/// or with a static key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionAuthV2 {
    Oauth,
    OwnApp,
    Key,
}

/// Whether the runner may use a connection's write tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionApprovalV2 {
    Approve,
    ReadOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionStatusV2 {
    Checking,
    Connected,
    NeedsSignin,
    NeedsKey,
    /// Saved; it applies when the conversation ends.
    Pending,
    Error,
}

/// One service the operator can add by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CatalogConnectionV2 {
    pub name: String,
    pub display_name: String,
    /// The accepted ways in, the preferred one first.
    #[schemars(length(min = 1))]
    pub auth: Vec<ConnectionAuthV2>,
    /// A picture in the screen bundle, `connections/<picture>.svg`. Absent
    /// draws a lettered tile.
    #[schemars(with = "String")]
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub picture: Option<String>,
    /// Said on the card before the user starts, such as an admin's approval.
    #[schemars(with = "String")]
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub notice: Option<String>,
    /// Where the user makes a key or registers their own app, shown as a QR.
    #[schemars(with = "String")]
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub setup_url: Option<String>,
    /// The redirect address the user's own app must list, exactly as it is.
    #[schemars(with = "String")]
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub redirect_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SavedConnectionV2 {
    pub name: String,
    pub display_name: String,
    pub auth: ConnectionAuthV2,
    pub status: ConnectionStatusV2,
    pub approval: ConnectionApprovalV2,
    /// A key, or an own app's id and secret, is stored. Never any part of it.
    pub key_set: bool,
    #[schemars(with = "String")]
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub picture: Option<String>,
}

/// What the phone is asked for while a connection waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionInputV2 {
    /// The service's own sign-in page.
    Signin,
    /// The Echo's one-time page for a key.
    Key,
    /// The Echo's one-time page for an own app's id and secret.
    App,
}

/// The one connection waiting for the phone. The page draws `url` as a QR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectionSigninV2 {
    pub name: String,
    pub input: ConnectionInputV2,
    pub url: String,
    pub expires_at_unix: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectionsV2 {
    pub version: SettingsVersionV2,
    pub catalog: Vec<CatalogConnectionV2>,
    pub connections: Vec<SavedConnectionV2>,
    #[schemars(with = "ConnectionSigninV2")]
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub signin: Option<ConnectionSigninV2>,
    /// Why the last attempt failed, in words for the page.
    #[schemars(with = "String")]
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum ConnectionOperationV2 {
    /// Add or sign in again. A catalog name takes no `url` or `header`.
    Connect {
        version: SettingsVersionV2,
        #[schemars(pattern(NAME_PATTERN))]
        name: String,
        #[schemars(with = "String", length(min = 1, max = 512))]
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
        url: Option<String>,
        /// Absent takes the service's preferred way.
        #[schemars(with = "ConnectionAuthV2")]
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
        auth: Option<ConnectionAuthV2>,
        /// The header a key goes in; absent is `Authorization: Bearer`.
        #[schemars(with = "String", pattern(HEADER_PATTERN))]
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
        header: Option<String>,
    },
    /// Give up the waiting sign-in.
    Cancel { version: SettingsVersionV2 },
    /// Remove a connection with its tokens, key and app.
    Disconnect {
        version: SettingsVersionV2,
        #[schemars(pattern(NAME_PATTERN))]
        name: String,
        confirm: ConfirmUnlink,
    },
    SetApproval {
        version: SettingsVersionV2,
        #[schemars(pattern(NAME_PATTERN))]
        name: String,
        approval: ConnectionApprovalV2,
    },
}

/// Private input, consumed explicitly at the bridge boundary. Neither Debug nor Display.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ConnectionSecretInput(String);

impl ConnectionSecretInput {
    #[must_use]
    pub fn into_inner(self) -> String {
        self.0
    }
}

/// Store one connection's key. Write-only.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectionKeyRequestV2 {
    pub version: SettingsVersionV2,
    #[schemars(with = "String", length(min = 1, max = 4096), extend("writeOnly" = true))]
    pub key: ConnectionSecretInput,
}

/// Store the user's own app for one connection. Write-only.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectionAppRequestV2 {
    pub version: SettingsVersionV2,
    #[schemars(length(min = 1, max = 512))]
    pub client_id: String,
    #[schemars(with = "String", length(min = 1, max = 4096), extend("writeOnly" = true))]
    pub client_secret: ConnectionSecretInput,
}
