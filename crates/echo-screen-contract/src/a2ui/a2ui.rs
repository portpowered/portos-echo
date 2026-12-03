//! A2UI 1.0 on the screen: the agent's messages to the page and the page's
//! messages back, with the two catalogs the page registers. See ADR 0044.
//!
//! The bridge sends each [`ServerMessage`] as one named `a2ui` SSE event to
//! streams that opted in with `a2ui=1`; the page posts each [`ClientMessage`] to
//! `/a2ui/actions`. Unknown fields and unknown message kinds are refused, unlike
//! the rest of this crate, because the agent writes these messages.

#[path = "basic.rs"]
pub mod basic;
#[path = "component.rs"]
pub mod component;
#[path = "echo.rs"]
pub mod echo;
#[path = "messages.rs"]
mod messages;
#[path = "page.rs"]
pub mod page;
#[path = "validate.rs"]
pub mod validate;
#[path = "values.rs"]
pub mod values;

pub use component::{Catalog, Component, Kind};
pub use messages::{
    ActionReport, CallRendererFunction, ClientMessage, CreateSurface, DeleteSurface, FunctionError, FunctionResponse,
    RendererError, ServerMessage, UpdateComponents, UpdateDataModel,
};

/// The protocol version every message carries.
pub const VERSION: &str = "1.0";
/// A2UI's basic catalog, as its v1.0 document names itself.
pub const BASIC_CATALOG_ID: &str = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json"; // lint-rules: allow-literal A2UI basic catalog identifier, never fetched
/// Our catalog's identifier. It is a name, never fetched.
pub const ECHO_CATALOG_ID: &str = "urn:portos:echo:a2ui:catalog:v1";
/// The SSE event name of a server message.
pub const EVENT: &str = "a2ui";
/// The `/events` query pair a page sends to receive [`EVENT`]s.
pub const OPT_IN: (&str, &str) = ("a2ui", "1");
/// Where the page posts its [`ClientMessage`]s.
pub const ACTIONS_PATH: &str = "/a2ui/actions";

/// The catalog an identifier names, if it is one of ours.
#[must_use]
pub fn catalog(id: &str) -> Option<Catalog> {
    match id {
        BASIC_CATALOG_ID => Some(Catalog::Basic),
        ECHO_CATALOG_ID => Some(Catalog::Echo),
        _ => None,
    }
}

impl Catalog {
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Basic => BASIC_CATALOG_ID,
            Self::Echo => ECHO_CATALOG_ID,
        }
    }
}
