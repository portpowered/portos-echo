use super::{Error, extension, relative};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod script;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    pub format: u8,
    pub name: String,
    pub version: String,
    pub layout: Option<Layout>,
    pub character: Option<Character>,
    /// The art's licence, when it is not the repository's (an SPDX expression).
    license: Option<String>,
    /// A plain-text notice the pack carries for its art.
    notice: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Layout {
    safe_area: Area,
    slots: Slots,
    stage: Stage,
    css: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Area {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Slots {
    clock: Option<Slot>,
    date: Option<Slot>,
    status: Option<Slot>,
    link_code: Option<Slot>,
    approval: Option<Slot>,
    error: Option<Slot>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Slot {
    x: f64,
    y: f64,
    color: Option<String>,
    font_scale: Option<f64>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Stage {
    anchor: Point,
    scale: f64,
    background: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Point {
    x: f64,
    y: f64,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Character {
    pub rest: String,
    /// A VRM model the page animates itself (ADR 0054); it carries no clips.
    vrm: Option<String>,
    /// A script character's `character.json` (character interface 1): the
    /// page runs its trusted entry script, which draws the character.
    script: Option<String>,
    #[serde(default)]
    states: BTreeMap<String, StateClip>,
    #[serde(default)]
    emotes: BTreeMap<String, Clip>,
    mouth: Option<Mouth>,
    /// A script character's gestures by emote name, from its `character.json`.
    #[serde(skip)]
    gestures: Vec<String>,
}

/// Stills of the whole character, one per mouth shape, shown over the
/// speaking pose in time with the voice. The vowel shapes are optional.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Mouth {
    closed: String,
    half: String,
    open: String,
    a: Option<String>,
    i: Option<String>,
    u: Option<String>,
    e: Option<String>,
    o: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StateClip {
    clip: Clip,
    enter: Option<Clip>,
    exit: Option<Clip>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Clip {
    webm: Option<String>,
    mp4: Option<String>,
    mode: Mode,
    /// Emotes only: the second of the clip a face holds while it shows.
    peak: Option<f64>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Loop,
    Once,
}

type Files = BTreeMap<String, Vec<u8>>;

pub(super) fn parse(files: &Files) -> Result<Manifest, Error> {
    let bytes = files.get("pack.json").ok_or(Error::Manifest)?;
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| Error::Manifest)?;
    if has_null(&value) {
        return Err(Error::Manifest);
    }
    let pack: Manifest = serde_json::from_slice(bytes).map_err(|_| Error::Manifest)?;
    if pack.format != 1
        || !name(&pack.name)
        || !version(&pack.version)
        || (pack.layout.is_none() && pack.character.is_none())
    {
        return Err(Error::Manifest);
    }
    if let Some(layout) = &pack.layout {
        layout.validate(files)?;
    }
    let mut pack = pack;
    if let Some(character) = &mut pack.character {
        character.gestures = character.validate(files)?;
    }
    if let Some(path) = &pack.notice {
        file(files, path, &["txt"])?;
    }
    if pack.license.as_deref().is_some_and(|value| !license(value)) {
        return Err(Error::Manifest);
    }
    // Validate every stylesheet and script, including unreferenced ones. No
    // dormant unsafe CSS, and no script the bridge does not trust.
    for (path, bytes) in files {
        match extension(path)? {
            "css" => super::css::validate(std::str::from_utf8(bytes).map_err(|_| Error::Css)?, files)?,
            "js" if !script::trusted(bytes) => return Err(Error::Script),
            _ => {}
        }
    }
    Ok(pack)
}

/// An SPDX licence expression: identifiers, `LicenseRef-` names and operators.
fn license(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" .+-()".contains(&b))
}

fn has_null(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => true,
        serde_json::Value::Object(fields) => fields.values().any(has_null),
        serde_json::Value::Array(values) => values.iter().any(has_null),
        _ => false,
    }
}

pub(super) fn name(value: &str) -> bool {
    value.len() <= 48
        && value.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub(super) fn version(value: &str) -> bool {
    let (release, pre) = value.split_once('-').map_or((value, None), |(v, p)| (v, Some(p)));
    let parts: Vec<_> = release.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        && pre.is_none_or(|p| {
            p.split('.')
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric()))
        })
}

fn file(files: &Files, path: &str, types: &[&str]) -> Result<(), Error> {
    relative(path)?;
    if !files.contains_key(path) || !types.contains(&extension(path)?) {
        return Err(Error::Reference);
    }
    Ok(())
}

fn percent(value: f64) -> bool {
    value.is_finite() && (0.0..=100.0).contains(&value)
}

fn color(value: &str) -> bool {
    value.len() == 7 && value.starts_with('#') && value[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

impl Layout {
    fn validate(&self, files: &Files) -> Result<(), Error> {
        let a = &self.safe_area;
        if ![a.x, a.y, a.width, a.height].into_iter().all(percent)
            || a.width == 0.0
            || a.height == 0.0
            || a.x + a.width > 100.0
            || a.y + a.height > 100.0
            || !percent(self.stage.anchor.x)
            || !percent(self.stage.anchor.y)
            || !(0.0..=2.0).contains(&self.stage.scale)
            || self.stage.scale == 0.0
            || !color(&self.stage.background)
        {
            return Err(Error::Manifest);
        }
        let s = &self.slots;
        for slot in [&s.clock, &s.date, &s.status, &s.link_code, &s.approval, &s.error]
            .into_iter()
            .flatten()
        {
            if !percent(slot.x)
                || !percent(slot.y)
                || slot.color.as_deref().is_some_and(|c| !color(c))
                || slot.font_scale.is_some_and(|scale| !(0.5..=2.0).contains(&scale))
            {
                return Err(Error::Manifest);
            }
        }
        if let Some(path) = &self.css {
            file(files, path, &["css"])?;
        }
        Ok(())
    }
}

/// The states a clip character may draw; `wake`, `dnd`, `timer` and `call`
/// have no contract state yet.
const STATES: [&str; 14] = [
    "idle",
    "disabled",
    "connecting",
    "listening",
    "thinking",
    "speaking",
    "muted",
    "setup",
    "approval",
    "error",
    "wake",
    "dnd",
    "timer",
    "call",
];

impl Character {
    /// The emotes this character draws, by name: its clips, or a script
    /// character's gestures.
    pub(super) fn emotes(&self) -> impl Iterator<Item = &str> {
        self.emotes.keys().chain(&self.gestures).map(String::as_str)
    }

    /// The VRM model's path, when the page animates the character itself.
    pub(super) fn vrm(&self) -> Option<&str> {
        self.vrm.as_deref()
    }

    /// The script draws the character: no model, clip or mouth still applies.
    fn validate_script(&self, files: &Files, definition: &str) -> Result<Vec<String>, Error> {
        if self.vrm.is_some() || !self.states.is_empty() || !self.emotes.is_empty() || self.mouth.is_some() {
            return Err(Error::Manifest);
        }
        file(files, definition, &["json"])?;
        script::validate(files, definition)
    }

    fn validate(&self, files: &Files) -> Result<Vec<String>, Error> {
        file(files, &self.rest, &["png", "webp"])?;
        if let Some(definition) = &self.script {
            return self.validate_script(files, definition);
        }
        if let Some(model) = &self.vrm {
            // The page animates a VRM character: no clip or mouth still applies.
            if !self.states.is_empty() || !self.emotes.is_empty() || self.mouth.is_some() {
                return Err(Error::Manifest);
            }
            file(files, model, &["vrm"])?;
            if !files.get(model).is_some_and(|bytes| bytes.starts_with(b"glTF")) {
                return Err(Error::Reference);
            }
        }
        for (state, clips) in &self.states {
            if !STATES.contains(&state.as_str()) {
                return Err(Error::Manifest);
            }
            for clip in [Some(&clips.clip), clips.enter.as_ref(), clips.exit.as_ref()]
                .into_iter()
                .flatten()
            {
                if clip.peak.is_some() {
                    return Err(Error::Manifest);
                }
                clip.validate(files)?;
            }
        }
        for (name, clip) in &self.emotes {
            if name.is_empty()
                || name.chars().count() > 128
                || clip.peak.is_some_and(|peak| !peak.is_finite() || peak < 0.0)
            {
                return Err(Error::Manifest);
            }
            clip.validate(files)?;
        }
        if let Some(mouth) = &self.mouth {
            let vowels = [&mouth.a, &mouth.i, &mouth.u, &mouth.e, &mouth.o];
            for path in [&mouth.closed, &mouth.half, &mouth.open]
                .into_iter()
                .chain(vowels.into_iter().flatten())
            {
                file(files, path, &["png", "webp"])?;
            }
        }
        Ok(Vec::new())
    }
}

impl Clip {
    fn validate(&self, files: &Files) -> Result<(), Error> {
        if self.webm.is_none() && self.mp4.is_none() {
            return Err(Error::Manifest);
        }
        if let Some(path) = &self.webm {
            file(files, path, &["webm"])?;
        }
        if let Some(path) = &self.mp4 {
            file(files, path, &["mp4"])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn parsed(mouth: &Value) -> Result<(), Error> {
        let pack = json!({"format":1,"name":"template","version":"0.1.0",
            "character":{"rest":"rest.png","mouth":mouth}});
        let files = Files::from([
            ("pack.json".into(), serde_json::to_vec(&pack).unwrap()),
            ("rest.png".into(), vec![1]),
            ("mouth/half.webp".into(), vec![2]),
            ("idle.webm".into(), vec![3]),
        ]);
        parse(&files).map(|_| ())
    }

    fn character(character: &Value) -> Result<(), Error> {
        let pack = json!({"format":1,"name":"template","version":"0.1.0","character":character});
        let files = Files::from([
            ("pack.json".into(), serde_json::to_vec(&pack).unwrap()),
            ("rest.png".into(), vec![1]),
            ("face.webm".into(), vec![3]),
        ]);
        parse(&files).map(|_| ())
    }

    #[test]
    fn pack_manifest_accepts_disabled_state() {
        let state = json!({"clip":{"webm":"face.webm","mode":"loop"}});
        let pack = json!({"rest":"rest.png","states":{"disabled":state}});
        assert_eq!(character(&pack), Ok(()));
    }

    #[test]
    fn pack_manifest_emote_peak_is_optional_non_negative_and_for_emotes_only() {
        let emote = |clip: Value| json!({"rest":"rest.png","emotes":{"angry":clip}});
        let clip = json!({"webm":"face.webm","mode":"once"});
        assert_eq!(character(&emote(clip.clone())), Ok(()));
        for (peak, expected) in [
            (json!(0.9), Ok(())),
            (json!(0), Ok(())),
            (json!(-0.1), Err(Error::Manifest)),
            (json!("0.9"), Err(Error::Manifest)),
            (Value::Null, Err(Error::Manifest)),
        ] {
            let mut clip = clip.clone();
            clip["peak"] = peak.clone();
            assert_eq!(character(&emote(clip)), expected, "{peak}");
        }
        let mut held = clip.clone();
        held["peak"] = json!(0.9);
        for state in [json!({"clip":held}), json!({"clip":clip,"enter":held})] {
            let states = json!({"rest":"rest.png","states":{"idle":state}});
            assert_eq!(character(&states), Err(Error::Manifest), "{state}");
        }
    }

    #[test]
    fn pack_manifest_vrm_character_needs_a_gltf_model_and_no_clips() {
        let model = |bytes: &[u8], character: Value| {
            let pack = json!({"format":1,"name":"template","version":"0.1.0","character":character});
            let files = Files::from([
                ("pack.json".into(), serde_json::to_vec(&pack).unwrap()),
                ("rest.png".into(), vec![1]),
                ("face.webm".into(), vec![3]),
                ("model.vrm".into(), bytes.to_vec()),
            ]);
            parse(&files).map(|pack| pack.character.unwrap().vrm().map(str::to_owned))
        };
        let vrm = json!({"rest":"rest.png","vrm":"model.vrm"});
        assert_eq!(model(b"glTF   ", vrm.clone()), Ok(Some("model.vrm".into())));
        for bytes in [&b"PK"[..], b"", b"gltf"] {
            assert_eq!(model(bytes, vrm.clone()), Err(Error::Reference), "{bytes:?}");
        }
        let clip = json!({"webm":"face.webm","mode":"once"});
        for (field, value) in [
            ("states", json!({"idle":{"clip":clip}})),
            ("emotes", json!({"happy":clip})),
            (
                "mouth",
                json!({"closed":"rest.png","half":"rest.png","open":"rest.png"}),
            ),
        ] {
            let mut character = vrm.clone();
            character[field] = value;
            assert_eq!(model(b"glTF", character), Err(Error::Manifest), "{field}");
        }
        for (path, error) in [
            ("face.webm", Error::Reference),
            ("absent.vrm", Error::Reference),
            ("../model.vrm", Error::Path),
        ] {
            let character = json!({"rest":"rest.png","vrm":path});
            assert_eq!(model(b"glTF", character), Err(error), "{path}");
        }
        // The rest still stays required; without a model the character plays clips.
        assert_eq!(model(b"glTF", json!({"vrm":"model.vrm"})), Err(Error::Manifest));
        assert_eq!(model(b"glTF", json!({"rest":"rest.png"})), Ok(None));
    }

    #[test]
    fn pack_manifest_mouth_set_needs_its_three_stills_and_takes_any_vowels() {
        let stills = json!({"closed":"rest.png","half":"mouth/half.webp","open":"rest.png"});
        assert_eq!(parsed(&stills), Ok(()));
        let mut vowels = stills.clone();
        vowels["a"] = "mouth/half.webp".into();
        vowels["o"] = "rest.png".into();
        assert_eq!(parsed(&vowels), Ok(()));
        for (field, value, error) in [
            ("open", Value::Null, Error::Manifest),
            ("open", json!(["rest.png"]), Error::Manifest),
            ("y", "rest.png".into(), Error::Manifest),
            ("half", "absent.png".into(), Error::Reference),
            ("u", "../rest.png".into(), Error::Path),
            ("e", "idle.webm".into(), Error::Reference),
        ] {
            let mut mouth = stills.clone();
            mouth[field] = value;
            assert_eq!(parsed(&mouth), Err(error), "{field}");
        }
        let mut partial = stills;
        partial.as_object_mut().unwrap().remove("closed");
        assert_eq!(parsed(&partial), Err(Error::Manifest));
    }
}
