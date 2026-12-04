//! Codex app-server dynamic-tool dispatch over the configured MCP catalog. No model client,
//! Live socket or process is owned here; the legacy delegation runner was deleted with the
//! direct Live owner (A5).
pub mod codex_dispatch;
