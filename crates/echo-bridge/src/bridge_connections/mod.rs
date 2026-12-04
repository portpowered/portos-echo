//! Connection sign-in on the phone (MCP connections plan, Task 5). While a
//! device-side MCP server's login waits, the phone's browser returns to the
//! Echo's Wi-Fi address on the connect callback port (8765). The callback front
//! ends TLS there with the Echo's own self-signed pair and hands the callback to
//! Codex's plain loopback listener. The Wi-Fi address comes from
//! `device_wifi::wifi_ipv4`. The connections owner (Task 7) opens and closes the
//! front around each login.
//!
//! `plain_text` (Task 14) turns an email's HTML into the plain text the screen
//! shows when the runner renders a connector result.
mod callback_front;
mod connect_tls;
mod plain_text;
#[cfg(test)]
mod tests;
