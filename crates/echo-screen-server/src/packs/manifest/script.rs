//! A script character: a `character.json` in Port OS's character pack format
//! (kind `script`, interface 1), whose entry script draws the character on
//! the page. Packs stay data: a script runs only when its SHA-256 is one the
//! bridge was built to trust, so an archive never brings its own code.
use super::{Error, Files, file};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// The scripts the screen may run, by SHA-256. Claudia's renderer, pinned
/// with the rest of her pack in `release/claudia.json`.
const TRUSTED: [&str; 1] = ["73295e70f08120b239f049b0f9e86111fd738fbcb202209fa0e40eab656fbed0"];

/// The parts of the definition the screen relies on; the page reads the rest.
#[derive(Deserialize)]
struct Definition {
    format: u8,
    kind: String,
    entry: String,
    #[serde(default)]
    assets: Vec<Asset>,
    frame: Frame,
    states: BTreeMap<String, String>,
    #[serde(default)]
    gestures: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Asset {
    path: String,
    bytes: u64,
    sha256: String,
}

#[derive(Deserialize)]
struct Frame {
    width: u32,
    height: u32,
}

pub(super) fn trusted(script: &[u8]) -> bool {
    let digest = hex::encode(Sha256::digest(script));
    TRUSTED.contains(&digest.as_str())
}

/// Checks the definition and that every asset it lists is in the pack with
/// its size and SHA-256. Returns the emote names it maps to gestures.
pub(super) fn validate(files: &Files, path: &str) -> Result<Vec<String>, Error> {
    let bytes = files.get(path).ok_or(Error::Reference)?;
    let definition: Definition = serde_json::from_slice(bytes).map_err(|_| Error::Manifest)?;
    if definition.format != 1
        || definition.kind != "script"
        || definition.frame.width == 0
        || definition.frame.height == 0
        || !definition.states.contains_key("idle")
    {
        return Err(Error::Manifest);
    }
    file(files, &definition.entry, &["js"])?;
    for asset in &definition.assets {
        let bytes = files.get(&asset.path).ok_or(Error::Reference)?;
        if bytes.len() as u64 != asset.bytes || hex::encode(Sha256::digest(bytes)) != asset.sha256 {
            return Err(Error::Digest);
        }
    }
    Ok(definition.gestures.into_keys().collect())
}

#[cfg(test)]
mod tests {
    use super::super::parse;
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn pack_script_trust_is_the_pinned_renderer() {
        let pin: Value = serde_json::from_str(include_str!("../../../../../release/claudia.json")).unwrap();
        assert_eq!(pin["files"]["character.js"].as_str(), Some(TRUSTED[0]));
        assert!(!trusted(b"window.portosCharacter.define({})"));
    }

    fn pack(script: &[u8], definition: &Value, extra: &[(&str, Value)]) -> Result<Vec<String>, Error> {
        let mut character = json!({"rest":"poster.png","script":"character.json"});
        for (field, value) in extra {
            character[*field] = value.clone();
        }
        let pack = json!({"format":1,"name":"claudia","version":"0.1.0","character":character,
            "license":"LicenseRef-Claudia","notice":"NOTICE.txt"});
        let files = Files::from([
            ("pack.json".into(), serde_json::to_vec(&pack).unwrap()),
            ("poster.png".into(), vec![1]),
            ("portrait.png".into(), vec![2, 2]),
            ("NOTICE.txt".into(), b"art notice".to_vec()),
            ("character.json".into(), serde_json::to_vec(definition).unwrap()),
            ("character.js".into(), script.to_vec()),
        ]);
        parse(&files).map(|pack| pack.character.unwrap().emotes().map(str::to_owned).collect())
    }

    fn definition() -> Value {
        let portrait = hex::encode(Sha256::digest([2, 2]));
        json!({"format":1,"name":"Claudia","kind":"script","entry":"character.js",
            "assets":[{"path":"portrait.png","bytes":2,"sha256":portrait}],
            "frame":{"width":1122,"height":1402,"crop":{"x":180,"y":20,"width":760,"height":1013}},
            "states":{"idle":"Idling","speaking":"Speaking"},
            "gestures":{"happy":"Celebrating","nod":"Nod"},"voice":"vale"})
    }

    #[test]
    fn pack_script_character_runs_only_a_trusted_entry_and_lists_its_gestures() {
        // No test can carry the real renderer: an untrusted one is refused
        // wherever it is, referenced or not.
        assert_eq!(pack(b"draw()", &definition(), &[]), Err(Error::Script));
        let still = json!({"format":1,"name":"claudia","version":"0.1.0","character":{"rest":"poster.png"}});
        let stray = Files::from([
            ("pack.json".into(), serde_json::to_vec(&still).unwrap()),
            ("poster.png".into(), vec![1]),
            ("extra.js".into(), b"draw()".to_vec()),
        ]);
        assert_eq!(parse(&stray).map(|_| ()), Err(Error::Script));
        // With the entry trusted, the rest of the definition is what is checked.
        let mut files = Files::from([("character.json".into(), serde_json::to_vec(&definition()).unwrap())]);
        files.insert("portrait.png".into(), vec![2, 2]);
        files.insert("character.js".into(), b"draw()".to_vec());
        assert_eq!(
            validate(&files, "character.json"),
            Ok(vec!["happy".into(), "nod".into()])
        );
        for (field, value, error) in [
            ("kind", json!("layered"), Error::Manifest),
            ("format", json!(2), Error::Manifest),
            ("states", json!({"speaking":"Speaking"}), Error::Manifest),
            ("frame", json!({"width":0,"height":1402}), Error::Manifest),
            ("entry", json!("character.json"), Error::Reference),
            ("entry", json!("../character.js"), Error::Path),
            (
                "assets",
                json!([{"path":"portrait.png","bytes":2,"sha256":"00"}]),
                Error::Digest,
            ),
            (
                "assets",
                json!([{"path":"absent.png","bytes":2,"sha256":"00"}]),
                Error::Reference,
            ),
        ] {
            let mut definition = definition();
            definition[field] = value;
            files.insert("character.json".into(), serde_json::to_vec(&definition).unwrap());
            assert_eq!(validate(&files, "character.json"), Err(error), "{field}");
        }
    }

    #[test]
    fn pack_script_character_takes_no_clips_and_names_its_notice_and_license() {
        let clip = json!({"webm":"face.webm","mode":"once"});
        for (field, value) in [
            ("vrm", json!("model.vrm")),
            ("emotes", json!({"happy":clip})),
            ("states", json!({"idle":{"clip":clip}})),
        ] {
            assert_eq!(
                pack(b"", &definition(), &[(field, value)]),
                Err(Error::Manifest),
                "{field}"
            );
        }
        let manifest = |license: &str, notice: &str| {
            let pack = json!({"format":1,"name":"claudia","version":"0.1.0","character":{"rest":"poster.png"},
                "license":license,"notice":notice});
            let files = Files::from([
                ("pack.json".into(), serde_json::to_vec(&pack).unwrap()),
                ("poster.png".into(), vec![1]),
                ("NOTICE.txt".into(), vec![1]),
            ]);
            parse(&files).map(|_| ())
        };
        assert_eq!(manifest("LicenseRef-Claudia AND Apache-2.0", "NOTICE.txt"), Ok(()));
        assert_eq!(manifest("Apache-2.0; rm", "NOTICE.txt"), Err(Error::Manifest));
        assert_eq!(manifest("", "NOTICE.txt"), Err(Error::Manifest));
        assert_eq!(manifest("LicenseRef-Claudia", "poster.png"), Err(Error::Reference));
        assert_eq!(manifest("LicenseRef-Claudia", "absent.txt"), Err(Error::Reference));
    }
}
