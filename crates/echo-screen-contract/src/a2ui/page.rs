//! What the page reports about a surface, beyond what A2UI defines. Each report
//! is an A2UI `action` with a reserved `echo.` name; the bridge handles it and
//! never passes it to a model. Agent-authored actions may not use the prefix.

use super::messages::{ActionReport, CreateSurface};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Action names starting with this belong to the page, not the agent.
pub const PREFIX: &str = "echo.";

/// Renderer error codes the page sends besides A2UI's validation codes.
pub const EMBED_REFUSED: &str = "EMBED_REFUSED";
pub const RENDER_FAILED: &str = "RENDER_FAILED";

/// The `createSurface.metadata.extensions` key that says where a surface goes
/// (owner 2026-12-05). A2UI extension keys are UAX #31 identifiers, so the
/// namespace is joined with `_`, not `.`.
pub const PLACEMENT: &str = "echo_placement";

/// Where the agent asks a surface to go. Absent means `Auto`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    /// The right-side card slot beside the full-size face.
    Side,
    /// The whole screen below the face's badge.
    Full,
    /// The side slot while the content fits it, else the whole screen.
    #[default]
    Auto,
}

impl Placement {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Side => "side",
            Self::Full => "full",
            Self::Auto => "auto",
        }
    }

    /// The placement a `createSurface` asks for. Other extension keys are
    /// not ours and are ignored.
    ///
    /// # Errors
    ///
    /// The extension holds anything but `"side"`, `"full"` or `"auto"`.
    pub fn of(create: &CreateSurface) -> Result<Self, &'static str> {
        let value = create
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.extensions.as_ref())
            .and_then(|extensions| extensions.get(PLACEMENT));
        match value {
            None => Ok(Self::Auto),
            Some(value) => {
                serde_json::from_value(value.clone()).map_err(|_| "echo_placement is \"side\", \"full\" or \"auto\"")
            }
        }
    }
}

/// Where the page put a surface (`echo.placed`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placed {
    /// In the side slot, the face full size beside it.
    Side,
    /// The whole screen: asked for, or a `Gallery`, `WebVideo` or `Map`.
    #[default]
    Full,
    /// Asked for the side, moved to the whole screen: it overflowed the slot.
    Overflow,
    /// Asked for the side, but there is no slot (`SlotMiss`): the whole screen.
    NoSlot,
}

impl Placed {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Side => "side",
            Self::Full => "full",
            Self::Overflow => "overflow",
            Self::NoSlot => "no_slot",
        }
    }
}

/// Why a side surface found no slot (`no_slot`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotMiss {
    /// The presentation had no box to measure.
    NoArea,
    /// No pack face was shown to sit beside.
    NoStage,
    /// The slot was narrower than a card.
    Narrow,
}

impl SlotMiss {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoArea => "no_area",
            Self::NoStage => "no_stage",
            Self::Narrow => "narrow",
        }
    }
}

/// Where the page put a surface and, for the trace only, what it measured: with
/// `no_slot`, why and the presentation area and slot's left edge in CSS px;
/// always, the box the surface was given (0 when it has none).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacedAt {
    pub placement: Placed,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot_miss: Option<SlotMiss>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area_w: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area_h: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_w: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_h: Option<u32>,
}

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

/// What a drawn surface is made of (`echo.rendered`), for the trace only:
/// structure, never a value. Component types counted, the type tree with a
/// repeated part written once as `Part x3`, the pictures shown, the items
/// drawn as a picture beside words, and the Icon names dropped. Every field
/// may be absent; `{}` is a surface rendered with nothing said about it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shape {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub types: BTreeMap<String, u32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tree: String,
    #[serde(default)]
    pub images: u32,
    #[serde(default)]
    pub picture_rows: u32,
    #[serde(default)]
    pub dropped_icons: u32,
}

impl Shape {
    /// Most types kept and the longest tree, in characters.
    pub const TYPES: usize = 40;
    pub const TREE: usize = 512;

    /// The shape with anything that is not structure taken out, so it can go
    /// to a trace: type names are `PascalCase` words of at most 32 letters;
    /// the tree holds only letters, digits, `(`, `)` and `,`, else it is cut.
    #[must_use]
    pub fn clean(mut self) -> Self {
        let named = |name: &str| {
            name.len() <= 32
                && name.starts_with(|c: char| c.is_ascii_uppercase())
                && name.chars().all(|c| c.is_ascii_alphabetic())
        };
        self.types = self
            .types
            .into_iter()
            .filter(|(name, _)| named(name))
            .take(Self::TYPES)
            .collect();
        let structural = |c: char| c.is_ascii_alphanumeric() || matches!(c, '(' | ')' | ',');
        if self.tree.len() > Self::TREE || !self.tree.chars().all(structural) {
            self.tree.clear();
        }
        self
    }
}

/// A page report, read from an action's `name` and `context`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageReport {
    /// `echo.rendered`: the surface is on screen, and what it is made of.
    Rendered(Shape),
    /// `echo.close`: the user touched the close control.
    Close,
    /// `echo.media`: a video or audio component changed state.
    Media(Media),
    /// `echo.gallery`: the user moved a gallery by touch.
    Gallery(GalleryMoved),
    /// `echo.scroll`: the user scrolled the surface; it counts as a touch.
    Scroll,
    /// `echo.placed`: where the surface went, once drawn and on each change.
    Placed(PlacedAt),
}

impl PageReport {
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Rendered(_) => "echo.rendered",
            Self::Close => "echo.close",
            Self::Media(_) => "echo.media",
            Self::Gallery(_) => "echo.gallery",
            Self::Scroll => "echo.scroll",
            Self::Placed(_) => "echo.placed",
        }
    }

    /// The action context the page sends with this report.
    #[must_use]
    pub fn context(&self) -> Map<String, Value> {
        let value = match self {
            Self::Close | Self::Scroll => Ok(Value::Object(Map::new())),
            Self::Rendered(shape) => serde_json::to_value(shape),
            Self::Media(media) => serde_json::to_value(media),
            Self::Gallery(moved) => serde_json::to_value(moved),
            Self::Placed(placed) => serde_json::to_value(placed),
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
            "echo.rendered" => serde_json::from_value(context).map(Self::Rendered),
            "echo.close" => serde_json::from_value::<Empty>(context).map(|_| Self::Close),
            "echo.media" => serde_json::from_value(context).map(Self::Media),
            "echo.gallery" => serde_json::from_value(context).map(Self::Gallery),
            "echo.scroll" => serde_json::from_value::<Empty>(context).map(|_| Self::Scroll),
            "echo.placed" => serde_json::from_value(context).map(Self::Placed),
            other => return Some(Err(format!("unknown page report `{other}`"))),
        };
        Some(report.map_err(|error| format!("{}: {error}", action.name)))
    }
}
