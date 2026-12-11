//! T1/T2: the format refuses each broken rule by field and reason, never the
//! value; the library keeps versions on disk, overrides and restores the
//! built-ins and skips invalid files; the art draws library emotes only under
//! a VRM pack; the page routes serve current definitions to a paired page.
use super::*;
use serde_json::{Value, json};
use std::path::Path;

fn shrug() -> Value {
    json!({"format":1,"name":"shrug","description":"Palms up and shoulders raised: I don't know.",
        "duration_ms":1800,"loop":false,"keyframes":[
            {"t_ms":0},
            {"t_ms":500,"ease":"out","bones":{"leftUpperArm":[0,0,-50],"rightUpperArm":[0,0,50],
                "leftLowerArm":[0,-110,0],"rightLowerArm":[0,110,0],"head":[0,0,8]},
             "expressions":{"surprised":0.3},"hands":{"left":"open","right":"open"}},
            {"t_ms":1300,"bones":{"head":[0,0,-8]}},
            {"t_ms":1800}]})
}

fn named(name: &str, description: &str) -> Value {
    let mut emote = shrug();
    emote["name"] = name.into();
    emote["description"] = description.into();
    emote
}

/// `value` with the JSON pointer `path` set, or removed when `new` is none.
fn with(value: &Value, path: &str, new: Option<Value>) -> Value {
    let mut value = value.clone();
    let (parent, key) = path.rsplit_once('/').unwrap();
    let target = value.pointer_mut(parent).unwrap();
    if let Value::Array(items) = target {
        items[key.parse::<usize>().unwrap()] = new.unwrap();
    } else if let Some(new) = new {
        target.as_object_mut().unwrap().insert(key.into(), new);
    } else {
        target.as_object_mut().unwrap().remove(key);
    }
    value
}

#[test]
fn emote_format_accepts_the_documented_example_and_its_limits() {
    let emote = Emote::parse(&shrug()).unwrap();
    assert_eq!((emote.name(), emote.keyframes()), ("shrug", 4));
    assert_eq!(Emote::parse(&emote.to_json()).unwrap(), emote);
    // `loop` is optional and defaults to false.
    let unlooped = with(&shrug(), "/loop", None);
    assert_eq!(Emote::parse(&unlooped).unwrap().to_json()["loop"], false);
    for (path, value) in [
        ("/keyframes/1/bones/hips", json!([30, -30, 0])),
        ("/keyframes/1/bones/head", json!([80, -80, 80.0])),
        ("/keyframes/1/bones/leftUpperArm", json!([180, -180, 0])),
        (
            "/keyframes/1/expressions",
            json!({"blinkLeft":0,"blinkRight":1,"aa":0.5}),
        ),
        ("/keyframes/1/look", json!({"yaw":-40,"pitch":30})),
        ("/keyframes/1/hands", json!({"right":"thumbs_up"})),
        ("/keyframes/2/ease", json!("inOut")),
        ("/description", json!("x".repeat(200))),
        ("/name", json!(format!("a{}", "_9".repeat(15)))),
    ] {
        assert!(Emote::parse(&with(&shrug(), path, Some(value))).is_ok(), "{path}");
    }
}

/// Each broken rule as `(pointer, new JSON or "-" to remove, field, reason)`.
const REFUSALS: [(&str, &str, &str, &str); 34] = [
    ("/format", "2", "format", "unsupported"),
    ("/name", r#""Shrug""#, "name", "bad_name"),
    ("/name", r#""aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa""#, "name", "bad_name"),
    ("/name", "7", "name", "wrong_type"),
    ("/name", "-", "name", "missing"),
    ("/description", r#""""#, "description", "empty"),
    ("/description", "null", "description", "wrong_type"),
    ("/duration_ms", "299", "duration_ms", "out_of_range"),
    ("/duration_ms", "8001", "duration_ms", "out_of_range"),
    ("/duration_ms", "-1", "duration_ms", "out_of_range"),
    ("/duration_ms", "1.5", "duration_ms", "wrong_type"),
    ("/loop", r#""yes""#, "loop", "wrong_type"),
    ("/colour", r#""red""#, "colour", "unknown_field"),
    ("/keyframes", r#"[{"t_ms":0}]"#, "keyframes", "too_few"),
    ("/keyframes/1/tempo", "1", "keyframes[1].tempo", "unknown_field"),
    ("/keyframes/1/t_ms", "-", "keyframes[1].t_ms", "missing"),
    ("/keyframes/0/t_ms", "5", "keyframes[0].t_ms", "must_be_zero"),
    ("/keyframes/2/t_ms", "500", "keyframes[2].t_ms", "not_ascending"),
    ("/keyframes/2/t_ms", "1900", "keyframes[2].t_ms", "out_of_range"),
    ("/keyframes/3/t_ms", "1700", "keyframes[3].t_ms", "must_equal_duration"),
    ("/keyframes/1/ease", r#""bounce""#, "keyframes[1].ease", "unknown_value"),
    (
        "/keyframes/2/bones/head/0",
        "81",
        "keyframes[2].bones.head[0]",
        "out_of_range",
    ),
    (
        "/keyframes/1/bones/hips",
        "[0,31,0]",
        "keyframes[1].bones.hips[1]",
        "out_of_range",
    ),
    (
        "/keyframes/1/bones/head",
        r#"[0,"0",0]"#,
        "keyframes[1].bones.head[1]",
        "wrong_type",
    ),
    (
        "/keyframes/1/bones/head",
        "[0,0]",
        "keyframes[1].bones.head",
        "wrong_type",
    ),
    (
        "/keyframes/1/bones/leftUpperLeg",
        "[0,0,0]",
        "keyframes[1].bones.leftUpperLeg",
        "unknown_bone",
    ),
    (
        "/keyframes/1/bones/no such bone",
        "[0,0,0]",
        "keyframes[1].bones.*",
        "unknown_bone",
    ),
    (
        "/keyframes/1/expressions/smirk",
        "0.5",
        "keyframes[1].expressions.smirk",
        "unknown_expression",
    ),
    (
        "/keyframes/1/expressions/surprised",
        "1.2",
        "keyframes[1].expressions.surprised",
        "out_of_range",
    ),
    (
        "/keyframes/1/look",
        r#"{"yaw":41,"pitch":0}"#,
        "keyframes[1].look.yaw",
        "out_of_range",
    ),
    (
        "/keyframes/1/look",
        r#"{"yaw":0}"#,
        "keyframes[1].look.pitch",
        "missing",
    ),
    (
        "/keyframes/1/hands/left",
        r#""wave""#,
        "keyframes[1].hands.left",
        "unknown_value",
    ),
    (
        "/keyframes/1/hands/middle",
        r#""open""#,
        "keyframes[1].hands.middle",
        "unknown_field",
    ),
    ("/keyframes", "many", "keyframes", "too_many"),
];

#[test]
fn emote_format_refuses_each_rule_by_field_and_reason_without_the_value() {
    let long = json!("x".repeat(201));
    let many = Value::Array((0..33).map(|t| json!({"t_ms": t * 50})).collect());
    let cases = REFUSALS.iter().map(|&(path, text, field, reason)| {
        let value = match text {
            "-" => None,
            "many" => Some(many.clone()),
            text => Some(serde_json::from_str(text).unwrap()),
        };
        (path, value, field, reason)
    });
    let cases = cases.chain([("/description", Some(long), "description", "too_long")]);
    for (path, value, field, reason) in cases {
        let refusal = Emote::parse(&with(&shrug(), path, value)).unwrap_err();
        assert_eq!((refusal.field.as_str(), refusal.reason), (field, reason), "{path}");
        // The field names a path, never what the agent wrote there.
        for text in ["Shrug", "bounce", "wave", "red", "xxxx"] {
            assert!(!refusal.field.contains(text), "{path}");
        }
    }
}

#[test]
fn emote_format_refuses_a_valid_definition_over_16_kib() {
    // Every channel on every keyframe is valid, but too much: over 16 KiB.
    let bones = format::BONES
        .iter()
        .map(|bone| (bone.0.to_owned(), json!([1.25, 1.25, 1.25])));
    let faces = format::EXPRESSIONS.iter().map(|face| ((*face).to_owned(), json!(0.5)));
    let (bones, faces): (serde_json::Map<_, _>, serde_json::Map<_, _>) = (bones.collect(), faces.collect());
    let full: Vec<Value> = (0..32)
        .map(|index| {
            json!({"t_ms": index * 50, "ease":"linear", "bones": bones, "expressions": faces,
                "look":{"yaw":1.5,"pitch":1.5},"hands":{"left":"relaxed","right":"relaxed"}})
        })
        .collect();
    let mut large = with(&shrug(), "/keyframes", Some(full.into()));
    large["duration_ms"] = 1550.into();
    assert_eq!(Emote::parse(&large).unwrap_err().reason, "too_large");
}

#[test]
fn emote_builtins_are_the_faces_and_gestures_and_each_holds_a_pose() {
    for text in builtin::DEFINITIONS {
        let parsed = Emote::parse(&serde_json::from_str(text).unwrap());
        assert!(parsed.is_ok(), "{text}: {:?}", parsed.err());
    }
    let names: Vec<_> = builtin::all().iter().map(Emote::name).collect();
    assert_eq!(names, BUILTIN_NAMES);
    for emote in builtin::all() {
        assert_eq!(Emote::parse(&emote.to_json()).as_ref(), Ok(emote));
        // A show outlasts one pass: the last keyframe must hold a face, not drop it.
        let json = emote.to_json();
        let last = json["keyframes"].as_array().unwrap().last().unwrap().clone();
        assert!(last.as_object().unwrap().len() > 1, "{}", emote.name());
    }
    let rules = rules();
    for rule in [
        "duration_ms: 300-8000",
        "keyframes: 2-32",
        "hips 30, ",
        "rightHand 90.",
        "yaw \u{b1}40",
    ] {
        assert!(rules.contains(rule), "{rule}");
    }
}

fn files(directory: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort_by_key(|name| name.trim_end_matches(".json").parse::<u32>().unwrap_or(u32::MAX));
    names
}

#[tokio::test]
async fn emote_library_keeps_the_last_ten_versions_on_disk_across_a_restart() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("emotes");
    let (library, skipped) = EmoteLibrary::open(&root);
    assert_eq!(skipped, []);
    for version in 1..=11 {
        let written = library.save(named("shrug", &format!("v{version}"))).await.unwrap();
        let expected = Written {
            name: "shrug".into(),
            version,
            created: version == 1,
            keyframes: 4,
        };
        assert_eq!(written, expected);
    }
    // The 11th save deleted the oldest; no temporary file is left behind.
    let expected: Vec<String> = (2..=11).map(|version| format!("{version}.json")).collect();
    assert_eq!(files(&root.join("shrug")), expected);
    let found = library.get("shrug", None).await.unwrap();
    assert_eq!((found.version, found.emote.description()), (11, "v11"));
    assert_eq!(found.versions, (2..=11).collect::<Vec<_>>());
    assert_eq!(library.get("shrug", Some(2)).await.unwrap().emote.description(), "v2");
    assert_eq!(library.get("shrug", Some(1)).await, Err(LibraryError::Unknown));
    assert_eq!(library.get("nope", None).await, Err(LibraryError::Unknown));
    // A refused definition writes nothing.
    let refused = library.save(with(&shrug(), "/duration_ms", Some(json!(1)))).await;
    let refusal = Refusal {
        field: "duration_ms".into(),
        reason: "out_of_range",
    };
    assert_eq!(refused, Err(LibraryError::Invalid(refusal)));
    assert_eq!(files(&root.join("shrug")).len(), 10);
    // A restart reads the same library back.
    let (again, skipped) = EmoteLibrary::open(&root);
    assert_eq!(skipped, []);
    assert_eq!(again.current("shrug"), Some((found.emote, 11)));
    let listed = again.list().into_iter().find(|emote| emote.name == "shrug").unwrap();
    assert_eq!((listed.version, listed.builtin, listed.overridden), (11, false, false));
}

#[tokio::test]
async fn emote_library_overrides_a_builtin_and_removing_it_restores_the_builtin() {
    let home = tempfile::tempdir().unwrap();
    let (library, _) = EmoteLibrary::open(&home.path().join("emotes"));
    let happy = |library: &EmoteLibrary| library.list().into_iter().find(|emote| emote.name == "happy").unwrap();
    assert_eq!((happy(&library).version, happy(&library).overridden), (0, false));
    let written = library.save(named("happy", "A bigger grin.")).await.unwrap();
    assert_eq!((written.version, written.created), (1, true));
    let listed = happy(&library);
    assert_eq!((listed.version, listed.builtin, listed.overridden), (1, true, true));
    assert_eq!(listed.description, "A bigger grin.");
    let found = library.get("happy", None).await.unwrap();
    assert_eq!((found.version, found.versions), (1, vec![0, 1]));
    let original = library.get("happy", Some(0)).await.unwrap().emote;
    assert_eq!(&original, builtin::named("happy").unwrap());
    assert_eq!(library.remove("happy").await, Ok(true));
    assert_eq!((happy(&library).version, happy(&library).overridden), (0, false));
    assert!(!home.path().join("emotes/happy").exists());
    assert_eq!(library.remove("happy").await, Err(LibraryError::Builtin));
    assert_eq!(library.remove("nope").await, Err(LibraryError::Unknown));
    library.save(shrug()).await.unwrap();
    assert!(library.contains("shrug"));
    assert_eq!(library.remove("shrug").await, Ok(false));
    assert!(!library.contains("shrug"));
    assert_eq!(library.get("shrug", None).await, Err(LibraryError::Unknown));
    assert_eq!(library.list().len(), BUILTIN_NAMES.len());
}

#[tokio::test]
async fn emote_library_holds_at_most_64_saved_emotes() {
    let home = tempfile::tempdir().unwrap();
    let (library, _) = EmoteLibrary::open(&home.path().join("emotes"));
    for index in 0..MAX_EMOTES {
        library.save(named(&format!("e{index}"), "One of many.")).await.unwrap();
    }
    assert_eq!(
        library.save(named("e64", "One too many.")).await,
        Err(LibraryError::Full)
    );
    // Overriding a built-in is a new saved emote too; a new version is not.
    assert_eq!(library.save(named("happy", "Full.")).await, Err(LibraryError::Full));
    assert_eq!(library.save(named("e0", "Again.")).await.unwrap().version, 2);
    assert_eq!(library.list().len(), BUILTIN_NAMES.len() + MAX_EMOTES);
}

#[test]
fn emote_library_skips_invalid_files_at_load_and_never_serves_them() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("emotes");
    let write = |path: &str, value: &Value| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
    };
    write("shrug/1.json", &shrug());
    write(
        "shrug/2.json",
        &with(&shrug(), "/keyframes/2/bones/head/0", Some(json!(81))),
    );
    write("twirl/1.json", &shrug());
    write("Bad/1.json", &shrug());
    write("huge/1.json", &json!({"pad": "x".repeat(17_000)}));
    std::fs::create_dir_all(root.join(".removed-left/shrug")).unwrap();
    let (library, mut skipped) = EmoteLibrary::open(&root);
    skipped.sort_by(|a, b| (&a.name, a.version).cmp(&(&b.name, b.version)));
    let skip = |name: Option<&str>, version, field: &str, reason| Skipped {
        name: name.map(str::to_owned),
        version,
        field: field.into(),
        reason,
    };
    assert_eq!(
        skipped,
        [
            skip(None, None, "name", "bad_name"),
            skip(Some("huge"), Some(1), "emote", "too_large"),
            skip(Some("shrug"), Some(2), "keyframes[2].bones.head[0]", "out_of_range"),
            skip(Some("twirl"), Some(1), "name", "mismatch"),
        ]
    );
    assert_eq!(library.current("shrug").map(|(_, version)| version), Some(1));
    assert!(library.current("twirl").is_none() && !library.contains("twirl"));
    assert!(!root.join(".removed-left").exists());
}

#[tokio::test]
async fn emote_library_never_overwrites_a_skipped_version() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("emotes");
    std::fs::create_dir_all(root.join("shrug")).unwrap();
    std::fs::write(root.join("shrug/1.json"), "{").unwrap();
    let (library, skipped) = EmoteLibrary::open(&root);
    assert_eq!(skipped.len(), 1);
    let written = library.save(shrug()).await.unwrap();
    assert_eq!((written.version, written.created), (2, true));
    assert_eq!(std::fs::read_to_string(root.join("shrug/1.json")).unwrap(), "{");
}

#[tokio::test]
async fn emote_art_draws_library_emotes_only_under_a_vrm_pack() {
    let home = tempfile::tempdir().unwrap();
    let (library, _) = EmoteLibrary::open(&home.path().join("emotes"));
    library.save(shrug()).await.unwrap();
    let clips = EmoteArt::fixed(&["angry", "smug"], false, Some(library.clone()));
    let vrm = EmoteArt::fixed(&[], true, Some(library.clone()));
    for (name, clip, model, known) in [
        ("angry", true, true, true),
        ("smug", true, false, true),
        ("happy", false, true, true),
        ("shrug", false, true, true),
        ("twirl", false, false, false),
    ] {
        assert_eq!(clips.draws(name).await, clip, "{name}");
        assert_eq!(vrm.draws(name).await, model, "{name}");
        assert_eq!(clips.knows(name).await || vrm.knows(name).await, known, "{name}");
    }
    // A save is drawn at once and wakes the VRM pack's watchers only.
    let (mut drawn, quiet) = (vrm.changes().await, clips.changes().await);
    library.save(named("twirl", "A twirl.")).await.unwrap();
    assert!(vrm.draws("twirl").await && !clips.draws("twirl").await);
    assert!(drawn.has_changed() && !quiet.has_changed());
    drawn.changed().await.unwrap();
    // A new version of a known emote changes nothing the screen draws.
    library.save(named("twirl", "A bigger twirl.")).await.unwrap();
    assert!(!drawn.has_changed());
    library.remove("twirl").await.unwrap();
    assert!(!vrm.draws("twirl").await && drawn.has_changed());
    // Without a library a VRM pack still draws the built-ins.
    let bare = EmoteArt::fixed(&[], true, None);
    assert!(bare.draws("wink").await && !bare.draws("shrug").await && bare.library().is_none());
}

fn state(shelf: Shelf) -> crate::screen_http::HttpState {
    use tokio::sync::mpsc;
    let core = Core::new(&echo_contracts::secret::Secret::new("synthetic-screen-pair".into()));
    crate::screen_http::HttpState {
        core: Arc::new(Mutex::new(core)),
        actions: mpsc::channel(1).0,
        a2ui: mpsc::channel(1).0,
        stage: mpsc::channel(1).0,
        stop: watch::channel(false).1,
        drain: watch::channel(None).1,
        origin: "http://127.0.0.1:1".into(),
        build: "synthetic".into(),
        settings: None,
        wifi: None,
        emotes: shelf,
        media: Arc::default(),
        packs: Arc::default(),
        camera: None,
        camera_streams: None,
    }
}

async fn fetch(shelf: &Shelf, uri: &str) -> (axum::http::StatusCode, Value) {
    use axum::extract::{Path, State};
    let request = axum::http::Request::builder()
        .uri(uri)
        .body(axum::body::Body::empty())
        .unwrap();
    let route = uri.split('?').next().unwrap();
    let response = match route.strip_prefix("/emotes/v1/") {
        Some(name) => http::get(State(state(shelf.clone())), Path(name.to_owned()), request).await,
        None => http::list(State(state(shelf.clone())), request).await,
    };
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

#[tokio::test]
async fn emote_routes_serve_current_definitions_to_a_paired_page() {
    let shelf = Shelf::default();
    // Before the library opens, the page still gets the built-ins.
    let (status, body) = fetch(&shelf, "/emotes/v1/happy?token=synthetic-screen-pair").await;
    assert_eq!((status.as_u16(), &body["version"]), (200, &json!(0)));
    let home = tempfile::tempdir().unwrap();
    assert_eq!(shelf.open(&home.path().join("emotes")), []);
    let library = shelf.library.get().unwrap();
    library.save(named("happy", "A bigger grin.")).await.unwrap();
    library.save(shrug()).await.unwrap();
    library.save(shrug()).await.unwrap();
    let (status, body) = fetch(&shelf, "/emotes/v1?token=synthetic-screen-pair").await;
    assert_eq!(status.as_u16(), 200);
    let emotes = body["emotes"].as_array().unwrap();
    assert_eq!(emotes.len(), BUILTIN_NAMES.len() + 1);
    assert_eq!(
        emotes[0],
        json!({"name":"happy","description":"A bigger grin.","version":1,"builtin":true})
    );
    assert_eq!(
        emotes[BUILTIN_NAMES.len()],
        json!({"name":"shrug","description":"Palms up and shoulders raised: I don't know.","version":2,"builtin":false})
    );
    let (status, body) = fetch(&shelf, "/emotes/v1/shrug?token=synthetic-screen-pair").await;
    let mut expected = Emote::parse(&shrug()).unwrap().to_json();
    expected["version"] = 2.into();
    assert_eq!((status.as_u16(), body), (200, expected));
    for (uri, code) in [
        ("/emotes/v1/twirl?token=synthetic-screen-pair", 404),
        ("/emotes/v1/Bad?token=synthetic-screen-pair", 404),
        ("/emotes/v1/shrug", 401),
        ("/emotes/v1/shrug?token=wrong", 401),
        (
            "/emotes/v1?token=synthetic-screen-pair&token=synthetic-screen-pair",
            401,
        ),
    ] {
        assert_eq!(fetch(&shelf, uri).await.0.as_u16(), code, "{uri}");
    }
}
