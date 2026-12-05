//! The screen's Port OS interfaces: `generative-ui` 1.0 (canonical) and
//! `expression` 1.0 (provisional). Every interface, message and claim name the
//! bridge uses for them is here, so a rename is one edit.
//!
//! Commands arrive as [`super::Frame`]s in `CAPABILITY_PREFIX + interface`.
//! Each is answered by one report whose `requestId` is the frame's `header.id`
//! and whose reply is [`super::Reply::Ack`], [`super::Reply::GetSurfaceResponse`]
//! or the existing reason-code `error`. The bridge declares both interfaces in
//! a registration report ([`GenerativeUiRegistration`], [`ExpressionRegistration`]).

use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Map, Value};

/// The generative-ui interface (`port1/systems/zero/capability-interfaces/generative-ui`).
pub const GENERATIVE_UI: &str = "generative-ui";
/// The expression interface (`port1/systems/zero/capability-interfaces/expression`).
pub const EXPRESSION: &str = "expression";

pub const SHOW_SURFACE: &str = "show-surface";
pub const UPDATE_SURFACE: &str = "update-surface";
pub const CLOSE_SURFACE: &str = "close-surface";
pub const GET_SURFACE: &str = "get-surface";
pub const SHOW_EXPRESSION: &str = "show-expression";

/// The A2UI version every `a2ui` item and the registration name.
pub const CATALOG_VERSION: &str = "1.0";
/// The most A2UI bytes (the serialized `a2ui` list) one call may carry.
pub const MAX_PAYLOAD_BYTES: usize = 49_152;
/// Surface ids are 1 to 128 characters of `^[A-Za-z0-9][A-Za-z0-9._:-]*$`.
pub const MAX_SURFACE_ID: usize = 128;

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
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShowExpression {
    pub expression: Expression,
    #[serde(default)]
    pub duration_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
}

impl Expression {
    pub const ALL: [Self; 10] = [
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
    ];

    /// The face's name on the Echo (`show_emotion`'s `name`).
    #[must_use]
    pub fn face(self) -> &'static str {
        match self {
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
        }
    }
}

/// The empty acknowledgement of a command carried out.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Ack {}

/// `get-surface-response`: the surface the Echo holds, or none (`surfaceId` null).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetSurfaceResponse {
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

/// The `generativeUi` registration claim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GenerativeUiRegistration {
    pub catalog_version: &'static str,
    pub catalog_ids: Vec<&'static str>,
    pub max_payload_bytes: usize,
    pub display: Display,
    pub components: Vec<ComponentDescriptor>,
}

/// The `expression` registration claim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpressionRegistration {
    pub supported_expressions: Vec<Expression>,
}
