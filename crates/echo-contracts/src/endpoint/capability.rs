//! The interfaces a route declares: one `{name, version, configuration?}` per
//! interface it answers, `name` being the canonical namespace. They travel in
//! the route declaration ([`super::wire::declaration`]), never in a state report.
//!
//! The interface names and the route interface are Port OS's
//! (`portos_types::endpoint`); the configurations the Echo declares are its own.

use super::screen::{FacialExpressionConfiguration, GenerativeUiConfiguration};
use portos_types::endpoint::{InterfaceConfiguration, interfaces_within_bounds};
use serde::Serialize;

pub use portos_types::endpoint::{ASSISTANT_SESSION, CONNECTIVITY, REMINDERS_PROVIDER, SNAPSHOT, SPEAKER};

/// One interface the route answers, with the Echo's [`Configuration`].
pub type RouteInterface = portos_types::endpoint::RouteInterface<Configuration>;

/// An interface's own configuration; most interfaces have none.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Configuration {
    MediaPlayer(super::media::PlayerConfiguration),
    GenerativeUi(GenerativeUiConfiguration),
    FacialExpression(FacialExpressionConfiguration),
}

impl InterfaceConfiguration for Configuration {
    fn within_bounds(&self) -> bool {
        match self {
            Self::MediaPlayer(_) => true,
            Self::GenerativeUi(ui) => ui.within_bounds(),
            Self::FacialExpression(faces) => faces.within_bounds(),
        }
    }
}

/// Each interface once, each configuration inside its own bounds.
#[must_use]
pub fn within_bounds(interfaces: &[RouteInterface]) -> bool {
    interfaces_within_bounds(interfaces)
}
