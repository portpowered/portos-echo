//! The health endpoint lives in echo-bridge-core; this module binds it to the bridge's MCP grant.
use crate::bridge_mcp::Grant;
pub use echo_bridge_core::bridge_health::{Links, McpGrant, response};

/// The bridge's health endpoint.
pub(crate) type Health = echo_bridge_core::bridge_health::Health<Grant>;

impl McpGrant for Grant {
    fn health_status(&self) -> &'static str {
        Grant::health_status(self)
    }
}
