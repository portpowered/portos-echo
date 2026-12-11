//! One emote definition and its validation (docs/emotes.md, "The emote format").
//! A refusal names the JSON field and a reason code, never the value.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// The largest definition, as compact JSON.
pub(crate) const MAX_BYTES: usize = 16 * 1024;
const KEYFRAMES: std::ops::RangeInclusive<usize> = 2..=32;
const DURATION_MS: std::ops::RangeInclusive<u64> = 300..=8_000;
const DESCRIPTION_CHARS: usize = 200;
/// The humanoid bones an emote may turn, each with its limit in degrees.
pub(super) const BONES: [(&str, f64); 14] = [
    ("hips", 30.0),
    ("spine", 45.0),
    ("chest", 45.0),
    ("upperChest", 45.0),
    ("neck", 80.0),
    ("head", 80.0),
    ("leftShoulder", 45.0),
    ("rightShoulder", 45.0),
    ("leftUpperArm", 180.0),
    ("rightUpperArm", 180.0),
    ("leftLowerArm", 180.0),
    ("rightLowerArm", 180.0),
    ("leftHand", 90.0),
    ("rightHand", 90.0),
];
pub(super) const EXPRESSIONS: [&str; 13] = [
    "happy",
    "angry",
    "sad",
    "relaxed",
    "surprised",
    "aa",
    "ih",
    "ou",
    "ee",
    "oh",
    "blink",
    "blinkLeft",
    "blinkRight",
];
const EASES: [&str; 4] = ["linear", "in", "out", "inOut"];
const HANDS: [&str; 9] = [
    "relaxed",
    "open",
    "fist",
    "point",
    "peace",
    "three",
    "four",
    "thumbs_up",
    "middle_finger",
];
const LOOK: [(&str, f64); 2] = [("yaw", 40.0), ("pitch", 30.0)];

/// A validated emote. Only [`Emote::parse`] makes one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Emote {
    format: u8,
    name: String,
    description: String,
    duration_ms: u32,
    #[serde(rename = "loop", default)]
    looped: bool,
    keyframes: Vec<Keyframe>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Keyframe {
    t_ms: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ease: Option<Ease>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    bones: BTreeMap<String, [f64; 3]>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    expressions: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    look: Option<Look>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hands: Option<Hands>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Ease {
    Linear,
    In,
    Out,
    InOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Look {
    yaw: f64,
    pitch: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hands {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    left: Option<Hand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    right: Option<Hand>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Hand {
    Relaxed,
    Open,
    Fist,
    Point,
    Peace,
    Three,
    Four,
    ThumbsUp,
    MiddleFinger,
}

/// Why a definition was refused: the JSON path of the field and a reason
/// code such as `out_of_range`. It never carries the refused value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub field: String,
    pub reason: &'static str,
}

fn refuse<T>(field: &str, reason: &'static str) -> Result<T, Refusal> {
    Err(Refusal {
        field: field.to_owned(),
        reason,
    })
}

impl Emote {
    /// Validate a definition against every rule of the format.
    ///
    /// # Errors
    /// The first field that breaks a rule, with its reason.
    pub fn parse(value: &Value) -> Result<Self, Refusal> {
        if serde_json::to_vec(value).map_or(true, |bytes| bytes.len() > MAX_BYTES) {
            return refuse("emote", "too_large");
        }
        check(value)?;
        let emote: Self = serde_json::from_value(value.clone()).or_else(|_| refuse("emote", "wrong_type"))?;
        // Stored as written here: whole numbers gain a ".0", so check again.
        if serde_json::to_vec(&emote).map_or(true, |bytes| bytes.len() > MAX_BYTES) {
            return refuse("emote", "too_large");
        }
        Ok(emote)
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn description(&self) -> &str {
        &self.description
    }

    /// The length of one pass, in milliseconds.
    #[must_use]
    pub fn duration_ms(&self) -> u32 {
        self.duration_ms
    }

    /// How many keyframes it has.
    #[must_use]
    pub fn keyframes(&self) -> usize {
        self.keyframes.len()
    }

    /// The definition as JSON, the shape `save_emote` takes.
    #[must_use]
    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

/// Whether `name` is an emote name: `^[a-z][a-z0-9_]{0,31}$`.
#[must_use]
pub fn valid_name(name: &str) -> bool {
    name.len() <= 32
        && name.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn check(value: &Value) -> Result<(), Refusal> {
    let root = object(value, "emote")?;
    allow(
        root,
        "",
        &["format", "name", "description", "duration_ms", "loop", "keyframes"],
    )?;
    if integer(required(root, "", "format")?, "format")? != 1 {
        return refuse("format", "unsupported");
    }
    if !valid_name(string(required(root, "", "name")?, "name")?) {
        return refuse("name", "bad_name");
    }
    match string(required(root, "", "description")?, "description")?
        .chars()
        .count()
    {
        0 => return refuse("description", "empty"),
        count if count > DESCRIPTION_CHARS => return refuse("description", "too_long"),
        _ => {}
    }
    let duration = integer(required(root, "", "duration_ms")?, "duration_ms")?;
    if !DURATION_MS.contains(&duration) {
        return refuse("duration_ms", "out_of_range");
    }
    if root.get("loop").is_some_and(|looped| !looped.is_boolean()) {
        return refuse("loop", "wrong_type");
    }
    let Some(keyframes) = required(root, "", "keyframes")?.as_array() else {
        return refuse("keyframes", "wrong_type");
    };
    if keyframes.len() < *KEYFRAMES.start() {
        return refuse("keyframes", "too_few");
    }
    if keyframes.len() > *KEYFRAMES.end() {
        return refuse("keyframes", "too_many");
    }
    let mut last = None;
    for (index, frame) in keyframes.iter().enumerate() {
        let at = format!("keyframes[{index}]");
        let t = keyframe(frame, &at)?;
        let field = format!("{at}.t_ms");
        if index == 0 && t != 0 {
            return refuse(&field, "must_be_zero");
        }
        if t > duration {
            return refuse(&field, "out_of_range");
        }
        if last.is_some_and(|last| t <= last) {
            return refuse(&field, "not_ascending");
        }
        last = Some(t);
    }
    if last != Some(duration) {
        return refuse(
            &format!("keyframes[{}].t_ms", keyframes.len() - 1),
            "must_equal_duration",
        );
    }
    Ok(())
}

/// One keyframe's channels; returns its `t_ms`.
fn keyframe(value: &Value, at: &str) -> Result<u64, Refusal> {
    let frame = object(value, at)?;
    allow(frame, at, &["t_ms", "ease", "bones", "expressions", "look", "hands"])?;
    let t = integer(required(frame, at, "t_ms")?, &key(at, "t_ms"))?;
    if let Some(ease) = frame.get("ease") {
        one_of(ease, &key(at, "ease"), &EASES)?;
    }
    if let Some(bones) = frame.get("bones") {
        let at = key(at, "bones");
        for (bone, rotation) in object(bones, &at)? {
            let at = key(&at, bone);
            let Some((_, limit)) = BONES.iter().find(|(name, _)| name == bone) else {
                return refuse(&at, "unknown_bone");
            };
            let Some(parts) = rotation.as_array().filter(|parts| parts.len() == 3) else {
                return refuse(&at, "wrong_type");
            };
            for (axis, part) in parts.iter().enumerate() {
                bounded(part, &format!("{at}[{axis}]"), -limit, *limit)?;
            }
        }
    }
    if let Some(expressions) = frame.get("expressions") {
        let at = key(at, "expressions");
        for (name, weight) in object(expressions, &at)? {
            if !EXPRESSIONS.contains(&name.as_str()) {
                return refuse(&key(&at, name), "unknown_expression");
            }
            bounded(weight, &key(&at, name), 0.0, 1.0)?;
        }
    }
    if let Some(look) = frame.get("look") {
        let at = key(at, "look");
        let look = object(look, &at)?;
        allow(look, &at, &["yaw", "pitch"])?;
        for (axis, limit) in LOOK {
            bounded(required(look, &at, axis)?, &key(&at, axis), -limit, limit)?;
        }
    }
    if let Some(hands) = frame.get("hands") {
        let at = key(at, "hands");
        let hands = object(hands, &at)?;
        allow(hands, &at, &["left", "right"])?;
        for (side, shape) in hands {
            one_of(shape, &key(&at, side), &HANDS)?;
        }
    }
    Ok(t)
}

/// `at.name`, naming a key only when it is a plain identifier.
fn key(at: &str, name: &str) -> String {
    let plain = name.len() <= 32
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    let name = if plain { name } else { "*" };
    if at.is_empty() {
        name.to_owned()
    } else {
        format!("{at}.{name}")
    }
}

fn object<'a>(value: &'a Value, at: &str) -> Result<&'a Map<String, Value>, Refusal> {
    value.as_object().map_or_else(|| refuse(at, "wrong_type"), Ok)
}

fn allow(fields: &Map<String, Value>, at: &str, allowed: &[&str]) -> Result<(), Refusal> {
    match fields.keys().find(|name| !allowed.contains(&name.as_str())) {
        Some(name) => refuse(&key(at, name), "unknown_field"),
        None => Ok(()),
    }
}

fn required<'a>(fields: &'a Map<String, Value>, at: &str, name: &str) -> Result<&'a Value, Refusal> {
    fields.get(name).map_or_else(|| refuse(&key(at, name), "missing"), Ok)
}

fn string<'a>(value: &'a Value, at: &str) -> Result<&'a str, Refusal> {
    value.as_str().map_or_else(|| refuse(at, "wrong_type"), Ok)
}

fn integer(value: &Value, at: &str) -> Result<u64, Refusal> {
    match value.as_u64() {
        Some(number) => Ok(number),
        None if value.is_i64() => refuse(at, "out_of_range"),
        None => refuse(at, "wrong_type"),
    }
}

fn bounded(value: &Value, at: &str, low: f64, high: f64) -> Result<(), Refusal> {
    match value.as_f64() {
        Some(number) if (low..=high).contains(&number) => Ok(()),
        Some(_) => refuse(at, "out_of_range"),
        None => refuse(at, "wrong_type"),
    }
}

fn one_of(value: &Value, at: &str, names: &[&str]) -> Result<(), Refusal> {
    match value.as_str() {
        Some(name) if names.contains(&name) => Ok(()),
        Some(_) => refuse(at, "unknown_value"),
        None => refuse(at, "wrong_type"),
    }
}

/// The format's rules in one paragraph, from the same limits the validation
/// uses, for the `save_emote` tool's description.
#[must_use]
pub fn rules() -> String {
    let bones: Vec<String> = BONES.iter().map(|(bone, limit)| format!("{bone} {limit}")).collect();
    let look: Vec<String> = LOOK
        .iter()
        .map(|(axis, limit)| format!("{axis} \u{b1}{limit}"))
        .collect();
    format!(
        "An emote is {{format: 1, name: ^[a-z][a-z0-9_]{{0,31}}$, description: 1-{DESCRIPTION_CHARS} characters, \
        duration_ms: {}-{}, loop?: bool, keyframes: {}-{}}}. Each keyframe is {{t_ms, ease?, bones?, expressions?, \
        look?, hands?}}; t_ms rises strictly from 0 to duration_ms. ease: {}. bones: name -> [x, y, z] degrees, \
        each within \u{b1}limit: {}. expressions: name -> 0-1: {}. look: {{{}}} degrees. hands: {{left?, right?}} \
        each one of {}. A channel a keyframe leaves out keeps moving between the keyframes that name it.",
        DURATION_MS.start(),
        DURATION_MS.end(),
        KEYFRAMES.start(),
        KEYFRAMES.end(),
        EASES.join(", "),
        bones.join(", "),
        EXPRESSIONS.join(", "),
        look.join(", "),
        HANDS.join(", "),
    )
}
