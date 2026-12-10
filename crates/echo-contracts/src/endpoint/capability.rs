//! The interfaces a route declares: one `{name, version, configuration?}` per
//! interface it answers, `name` being the canonical namespace. They travel in
//! the route declaration ([`super::wire::declaration`]), never in a state report.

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
/// The reminders-provider wire interface.
pub const REMINDERS_PROVIDER: &str = "reminders-provider";
/// The connectivity interface: declared, with no messages.
pub const CONNECTIVITY: &str = "connectivity";

/// One interface the route answers.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RouteInterface {
    pub name: String,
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

impl RouteInterface {
    /// `interface` (its short name) at version 1.0.
    #[must_use]
    pub fn new(interface: &str, configuration: Option<Configuration>) -> Self {
        Self {
            name: format!("{CAPABILITY_PREFIX}{interface}"),
            version: VERSION,
            configuration,
        }
    }
}

/// Each interface once, each configuration inside its own bounds.
#[must_use]
pub fn within_bounds(interfaces: &[RouteInterface]) -> bool {
    let mut names: Vec<_> = interfaces.iter().map(|interface| &interface.name).collect();
    names.sort_unstable();
    names.dedup();
    names.len() == interfaces.len()
        && interfaces.iter().all(|interface| match &interface.configuration {
            None => true,
            Some(Configuration::GenerativeUi(ui)) => ui.within_bounds(),
            Some(Configuration::FacialExpression(faces)) => faces.within_bounds(),
        })
}
