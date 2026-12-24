//! Connections (MCP connections plan). The runner's six connection tools
//! (`tools`, Task 7) reach the per-call owner (`owner`, `login`) through the
//! call's tool session (`driver`), which keeps the saved list in the home
//! overlay, renders it into the app server's config and signs in on the phone.
//!
//! While a device-side MCP server's login waits, the phone's browser returns to
//! the Echo's Wi-Fi address on the connect callback port (8765). The callback
//! front (Task 5) ends TLS there with the Echo's own self-signed pair and hands
//! the callback to Codex's plain loopback listener; the owner opens and closes
//! it around each login. `bridge_state::credentials` removes a server's stored
//! tokens. `config_edits` renders the saved list into the app server's config.
//!
//! A service can also take a static key or the user's own app instead of its
//! own registration, and the Settings page can sign in with no call open
//! (`signin`).
//!
//! `witness` hands the owner to the T3 sign-in journey (Task 9).
//!
//! With `ChatGPT` sign-in a service can come from the account's `ChatGPT`
//! connectors instead (`chatgpt`, Task 11): the user links it in `ChatGPT`
//! and the Echo keeps only its own settings for it.
//!
//! `plain_text` (Task 14) turns an email's HTML into the plain text the screen
//! shows when the runner renders a connector result.
mod callback_front;
mod chatgpt;
mod config_edits;
mod connect_tls;
mod driver;
mod fixed_name;
mod login;
mod owner;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the runner renders connector results with it in a later task")
)]
mod plain_text;
mod signin;
#[cfg(test)]
mod tests;
pub mod tools;
#[doc(hidden)]
pub mod witness;

use crate::bridge_state::credentials;
pub use config_edits::{CURATED_APPS, config_edits};
pub use driver::{ConnectionDriver, ConnectionWiring, Outgoing};
pub use owner::{Connections, ConnectionsOptions};
pub use signin::{ConnectionBoard, ConnectionDesk, Due, Refusal, connection_env, sign_in};
pub use tools::{ConnectionRequest, ConnectionTool};
