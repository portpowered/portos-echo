//! The capabilities an endpoint declares: one `{interface, version,
//! configuration?}` per interface it answers, `interface` being the canonical
//! namespace. The list belongs to the endpoint's route declaration, never to a
//! state report; Port OS is settling where that declaration travels, so the
//! bridge builds it and sends it nowhere yet.

use super::{
    CAPABILITY_PREFIX, VERSION,
    screen::{FacialExpressionConfiguration, GenerativeUiConfiguration},
};
use serde::Serialize;

/// The snapshot interface (`get-snapshot`).
pub const SNAPSHOT: &str = "snapshot";
/// The speaker interface (`set-volume`, `adjust-volume`, `set-mute`).
pub const SPEAKER: &str = "speaker";
/// The assistant-session interface (`start-session`, `end-session`).
pub const ASSISTANT_SESSION: &str = "assistant-session";
/// Port OS refuses a capability list whose JSON is larger.
pub const MAX_CAPABILITIES_BYTES: usize = 60_000;

/// One interface the endpoint answers.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Capability {
    pub interface: String,
    pub version: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub configuration: Option<Configuration>,
}

/// An interface's own configuration; most interfaces have none.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Configuration {
    GenerativeUi(GenerativeUiConfiguration),
    FacialExpression(FacialExpressionConfiguration),
}

impl Capability {
    /// `interface` (its short name) at version 1.0.
    #[must_use]
    pub fn new(interface: &str, configuration: Option<Configuration>) -> Self {
        Self {
            interface: format!("{CAPABILITY_PREFIX}{interface}"),
            version: VERSION,
            configuration,
        }
    }
}

/// Inside Port OS's bounds: each interface once, each configuration inside
/// its own bounds, at most 60000 bytes in all.
#[must_use]
pub fn within_bounds(capabilities: &[Capability]) -> bool {
    let mut interfaces: Vec<_> = capabilities.iter().map(|capability| &capability.interface).collect();
    interfaces.sort_unstable();
    interfaces.dedup();
    interfaces.len() == capabilities.len()
        && capabilities.iter().all(|capability| match &capability.configuration {
            None => true,
            Some(Configuration::GenerativeUi(ui)) => ui.within_bounds(),
            Some(Configuration::FacialExpression(faces)) => faces.within_bounds(),
        })
        && serde_json::to_vec(capabilities).is_ok_and(|bytes| bytes.len() <= MAX_CAPABILITIES_BYTES)
}
