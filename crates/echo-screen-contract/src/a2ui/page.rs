//! What the page reports about a surface, beyond what A2UI defines. Each report
//! is an A2UI `action` with a reserved `echo.` name; the bridge handles it and
//! never passes it to a model. Agent-authored actions may not use the prefix.

use super::messages::ActionReport;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Action names starting with this belong to the page, not the agent.
pub const PREFIX: &str = "echo.";

/// Renderer error codes the page sends besides A2UI's validation codes.
pub const EMBED_REFUSED: &str = "EMBED_REFUSED";
pub const RENDER_FAILED: &str = "RENDER_FAILED";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaState {
    Playing,
    Paused,
    Resumed,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaReason {
    Listening,
    Speaking,
    Touch,
    Voice,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Media {
    pub state: MediaState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<MediaReason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GalleryMoved {
    pub index: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Empty {}

/// A page report, read from an action's `name` and `context`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageReport {
    /// `echo.rendered`: the surface is on screen.
    Rendered,
    /// `echo.close`: the user touched the close control.
    Close,
    /// `echo.media`: a video or audio component changed state.
    Media(Media),
    /// `echo.gallery`: the user moved a gallery by touch.
    Gallery(GalleryMoved),
    /// `echo.scroll`: the user scrolled the surface; it counts as a touch.
    Scroll,
}

impl PageReport {
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Rendered => "echo.rendered",
            Self::Close => "echo.close",
            Self::Media(_) => "echo.media",
            Self::Gallery(_) => "echo.gallery",
            Self::Scroll => "echo.scroll",
        }
    }

    /// The action context the page sends with this report.
    #[must_use]
    pub fn context(&self) -> Map<String, Value> {
        let value = match self {
            Self::Rendered | Self::Close | Self::Scroll => Ok(Value::Object(Map::new())),
            Self::Media(media) => serde_json::to_value(media),
            Self::Gallery(moved) => serde_json::to_value(moved),
        };
        match value {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        }
    }

    /// `None` for an agent action; `Some(Err)` for a malformed or unknown `echo.` name.
    #[must_use]
    pub fn read(action: &ActionReport) -> Option<Result<Self, String>> {
        if !action.name.starts_with(PREFIX) {
            return None;
        }
        let context = Value::Object(action.context.clone());
        let report = match action.name.as_str() {
            "echo.rendered" => serde_json::from_value::<Empty>(context).map(|_| Self::Rendered),
            "echo.close" => serde_json::from_value::<Empty>(context).map(|_| Self::Close),
            "echo.media" => serde_json::from_value(context).map(Self::Media),
            "echo.gallery" => serde_json::from_value(context).map(Self::Gallery),
            "echo.scroll" => serde_json::from_value::<Empty>(context).map(|_| Self::Scroll),
            other => return Some(Err(format!("unknown page report `{other}`"))),
        };
        Some(report.map_err(|error| format!("{}: {error}", action.name)))
    }
}
