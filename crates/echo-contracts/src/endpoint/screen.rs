//! The screen's Port OS interfaces: `generative-ui` 1.0 and
//! `facial-expression` 1.0. Every interface, message and claim name the bridge
//! uses for them is here, so a rename is one edit.
//!
//! Commands arrive as [`super::Frame`]s in `CAPABILITY_PREFIX + interface`.
//! The bridge answers each with one generic route message
//! ([`super::wire`]): the four surface commands with `get-surface-response`
//! ([`Surface`]), `get-components` with `get-components-response`
//! ([`Components`]), `show-expression` with an `attribute-report` of the
//! `expression` attribute ([`ExpressionState`]), and a refusal with
//! `error-dispatch` (an `INVALID_REQUEST` names the body's part as a JSON
//! Pointer). A face that times out reports `expression` `NEUTRAL` as plain
//! state. The route declaration carries each interface's configuration
//! ([`GenerativeUiConfiguration`], [`FacialExpressionConfiguration`]).

use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Map, Value};

/// The generative-ui interface (`port1/systems/zero/capability-interfaces/generative-ui`).
pub const GENERATIVE_UI: &str = "generative-ui";
/// The facial-expression interface (`port1/systems/zero/capability-interfaces/facial-expression`).
pub const FACIAL_EXPRESSION: &str = "facial-expression";

pub const SHOW_SURFACE: &str = "show-surface";
pub const UPDATE_SURFACE: &str = "update-surface";
pub const CLOSE_SURFACE: &str = "close-surface";
pub const GET_SURFACE: &str = "get-surface";
pub const GET_COMPONENTS: &str = "get-components";
pub const SHOW_EXPRESSION: &str = "show-expression";

/// The A2UI version every `a2ui` item and the configuration name.
pub const CATALOG_VERSION: &str = "1.0";
/// The most A2UI bytes (the serialized `a2ui` list) one call may carry.
pub const MAX_PAYLOAD_BYTES: usize = 49_152;
/// Surface ids are 1 to 128 characters of `^[A-Za-z0-9][A-Za-z0-9._:-]*$`.
pub const MAX_SURFACE_ID: usize = 128;
/// An `INVALID_REQUEST`'s `field` pointer is at most this long, or left out.
pub const MAX_FIELD: usize = 256;
/// An `INVALID_REQUEST`'s `reason` is cut to this many characters.
pub const MAX_REASON: usize = 512;
/// Port OS refuses a configuration with more catalog ids.
pub const MAX_CATALOG_IDS: usize = 8;
/// Port OS refuses a configuration with more components.
pub const MAX_COMPONENTS: usize = 32;
/// Port OS refuses a component name longer than this.
pub const MAX_COMPONENT_NAME: usize = 64;
/// Port OS refuses a `maxPayloadBytes` above this.
pub const MAX_PAYLOAD_LIMIT: usize = 65_536;
/// Port OS refuses a display density below this.
pub const MIN_DENSITY: f64 = 0.1;

/// The A2UI item kinds a `show-surface` may carry.
pub const SHOW_KINDS: [&str; 3] = ["createSurface", "updateComponents", "updateDataModel"];
/// The A2UI item kinds an `update-surface` may carry.
pub const UPDATE_KINDS: [&str; 2] = ["updateComponents", "updateDataModel"];

/// `show-surface` and `update-surface`: A2UI items for one surface.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SurfaceItems {
    pub surface_id: String,
    pub a2ui: Vec<Value>,
}

/// `close-surface`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloseSurface {
    pub surface_id: String,
}

/// `get-surface`: without an id, the surface on screen.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GetSurface {
    #[serde(default)]
    pub surface_id: Option<String>,
}

/// A surface id Port OS would accept.
#[must_use]
pub fn valid_surface_id(id: &str) -> bool {
    let mut chars = id.chars();
    id.len() <= MAX_SURFACE_ID
        && chars.next().is_some_and(|first| first.is_ascii_alphanumeric())
        && chars.all(|next| next.is_ascii_alphanumeric() || matches!(next, '.' | '_' | ':' | '-'))
}

/// `show-expression`: a face for `durationMs` (clamped by the Echo to 500 to 8000; default 4000).
/// `NEUTRAL` ends the face early and returns to the live assistant state.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShowExpression {
    pub expression: Expression,
    #[serde(default)]
    pub duration_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Expression {
    Happy,
    Sad,
    Angry,
    Surprised,
    Laughing,
    Love,
    Confused,
    Sleepy,
    Wink,
    Thinking,
    Neutral,
}

impl Expression {
    pub const ALL: [Self; 11] = [
        Self::Happy,
        Self::Sad,
        Self::Angry,
        Self::Surprised,
        Self::Laughing,
        Self::Love,
        Self::Confused,
        Self::Sleepy,
        Self::Wink,
        Self::Thinking,
        Self::Neutral,
    ];

    /// The face's name on the Echo (`show_emotion`'s `name`); none for `NEUTRAL`.
    #[must_use]
    pub fn face(self) -> Option<&'static str> {
        Some(match self {
            Self::Neutral => return None,
            Self::Happy => "happy",
            Self::Sad => "sad",
            Self::Angry => "angry",
            Self::Surprised => "surprised",
            Self::Laughing => "laughing",
            Self::Love => "love",
            Self::Confused => "confused",
            Self::Sleepy => "sleepy",
            Self::Wink => "wink",
            Self::Thinking => "thinking",
        })
    }
}

/// The `expression` claim: the face shown now, `NEUTRAL` when none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ExpressionState {
    pub value: Expression,
}

/// The `surface` reply claim of every surface command: the surface as the
/// command left it. With no surface held, `surfaceId` is null.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Surface {
    pub surface_id: Option<String>,
    pub visible: bool,
    pub sequence: u64,
    pub components: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_model: Option<Map<String, Value>>,
    pub display: Display,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_zone: Option<String>,
}

/// The screen a surface is drawn on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Display {
    pub width_px: u32,
    pub height_px: u32,
    pub width_dp: u32,
    pub height_dp: u32,
    pub density: Density,
    pub safe_area_inset_dp: u32,
    pub viewing_distance: ViewingDistance,
}

/// Pixels per dp, kept as a ratio so a report stays comparable; it is sent as a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Density {
    pub px: u32,
    pub dp: u32,
}

impl Serialize for Density {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_f64(f64::from(self.px) / f64::from(self.dp.max(1)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ViewingDistance {
    ArmLength,
    TenFoot,
}

/// The Echo Show 8's panel (1280 x 800) as the screen page lays it out (960 x 600 CSS px).
pub const ECHO_DISPLAY: Display = Display {
    width_px: 1280,
    height_px: 800,
    width_dp: 960,
    height_dp: 600,
    density: Density { px: 4, dp: 3 },
    safe_area_inset_dp: 0,
    viewing_distance: ViewingDistance::ArmLength,
};

/// One component the Echo renders: the JSON Schema of the component object
/// it accepts (with `id` and `component`) and how it draws it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ComponentDescriptor {
    pub name: &'static str,
    pub properties: Value,
    pub rendering: &'static str,
}

/// The `generative-ui` route interface's configuration: the component names only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GenerativeUiConfiguration {
    pub catalog_version: &'static str,
    pub catalog_ids: Vec<&'static str>,
    pub max_payload_bytes: usize,
    pub display: Display,
    pub supported_components: Vec<&'static str>,
}

impl GenerativeUiConfiguration {
    /// Inside Port OS's bounds: catalog version 1.0; 1 to 8 catalog ids; a
    /// payload limit of 1 to 65536 bytes; a display with positive sizes,
    /// density of at least 0.1 and an inset under half its width; 1 to 32
    /// distinct component names of at most 64 characters.
    #[must_use]
    pub fn within_bounds(&self) -> bool {
        let mut names = self.supported_components.clone();
        names.sort_unstable();
        names.dedup();
        self.catalog_version == CATALOG_VERSION
            && (1..=MAX_CATALOG_IDS).contains(&self.catalog_ids.len())
            && (1..=MAX_PAYLOAD_LIMIT).contains(&self.max_payload_bytes)
            && self.display.within_bounds()
            && (1..=MAX_COMPONENTS).contains(&self.supported_components.len())
            && names.len() == self.supported_components.len()
            && names
                .iter()
                .all(|name| (1..=MAX_COMPONENT_NAME).contains(&name.chars().count()))
    }
}

/// The `get-components-response` body: the configuration with each
/// component's full descriptor in place of its name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Components {
    pub catalog_version: &'static str,
    pub catalog_ids: Vec<&'static str>,
    pub max_payload_bytes: usize,
    pub display: Display,
    pub components: Vec<ComponentDescriptor>,
}

impl Components {
    /// The route configuration these descriptors are declared by.
    #[must_use]
    pub fn configuration(&self) -> GenerativeUiConfiguration {
        GenerativeUiConfiguration {
            catalog_version: self.catalog_version,
            catalog_ids: self.catalog_ids.clone(),
            max_payload_bytes: self.max_payload_bytes,
            display: self.display,
            supported_components: self.components.iter().map(|component| component.name).collect(),
        }
    }

    /// The configuration's bounds, and every descriptor has rendering notes
    /// and an object schema.
    #[must_use]
    pub fn within_bounds(&self) -> bool {
        self.configuration().within_bounds()
            && self
                .components
                .iter()
                .all(|component| !component.rendering.trim().is_empty() && component.properties["type"] == "object")
    }
}

impl Display {
    /// Positive sizes, density of at least 0.1, an inset under half the width.
    #[must_use]
    pub fn within_bounds(&self) -> bool {
        let sizes = [self.width_px, self.height_px, self.width_dp, self.height_dp];
        let density = f64::from(self.density.px) / f64::from(self.density.dp.max(1));
        sizes.iter().all(|size| *size > 0)
            && self.density.dp > 0
            && density >= MIN_DENSITY
            && self.safe_area_inset_dp.saturating_mul(2) < self.width_dp
    }
}

/// The `facial-expression` capability's configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FacialExpressionConfiguration {
    pub supported_expressions: Vec<Expression>,
}

impl FacialExpressionConfiguration {
    /// At least one expression, each listed once.
    #[must_use]
    pub fn within_bounds(&self) -> bool {
        let mut distinct = self.supported_expressions.clone();
        distinct.sort_unstable();
        distinct.dedup();
        !distinct.is_empty() && distinct.len() == self.supported_expressions.len()
    }
}
