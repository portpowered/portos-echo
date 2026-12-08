//! T2: the runner saves, reads, lists and removes emotes in a library on a
//! temporary home; `show_emotion` draws a saved emote under a VRM pack only;
//! a refusal names the field, never the value, and the next call goes on.
use super::super::{Art, Faces};
use crate::{bridge_mcp::bridge_presentation::Presentation, bridge_trace::Trace};
use echo_screen_contract::UiState;
use echo_screen_server::{EmoteArt, EmoteLibrary};
use serde_json::{Value, json};
use tokio::sync::mpsc;

struct World {
    faces: Faces,
    states: mpsc::Receiver<UiState>,
    trace: std::path::PathBuf,
    _root: tempfile::TempDir,
}

/// Faces over a library under a fresh home, drawing `clips`, VRM or not.
fn world(clips: &[&str], vrm: bool, opened: bool) -> World {
    let root = tempfile::tempdir().unwrap();
    let trace = root.path().join("trace");
    let (send, states) = mpsc::channel(8);
    let library = opened.then(|| EmoteLibrary::open(&root.path().join("emotes")).0);
    let art = Art::Pack(EmoteArt::fixed(clips, vrm, library));
    let faces = Faces::new(
        Presentation::new(Some(send)),
        Trace::open(&trace, "api_key").unwrap(),
        art,
    );
    World {
        faces,
        states,
        trace,
        _root: root,
    }
}

impl World {
    async fn call(&self, tool: &str, args: Value) -> (bool, Value) {
        let result = self.faces.call_tool(tool, &args).await.unwrap();
        (result.is_error, result.content)
    }

    /// The rows of one event, without their timing.
    fn rows(&self, event: &str) -> Vec<Value> {
        std::fs::read_to_string(&self.trace)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|row| row["event"] == event)
            .map(|mut row| {
                let fields = row.as_object_mut().unwrap();
                for key in ["event", "elapsed_ms", "provider_auth_mode"] {
                    fields.remove(key);
                }
                row
            })
            .collect()
    }
}

fn shrug(head: i32) -> Value {
    json!({"format":1,"name":"shrug","description":"Palms up: I don't know.","duration_ms":1800,
        "keyframes":[{"t_ms":0},{"t_ms":500,"bones":{"head":[0,0,head]},"hands":{"left":"open"}},{"t_ms":1800}]})
}

#[tokio::test]
async fn t2_emote_tools_save_read_list_and_show_a_new_emote_under_vrm() {
    let mut world = world(&[], true, true);
    assert_eq!(
        world.call("save_emote", json!({"emote":shrug(8)})).await,
        (false, json!({"saved":"shrug","version":1,"created":true}))
    );
    assert_eq!(
        world.call("save_emote", json!({"emote":shrug(12)})).await,
        (false, json!({"saved":"shrug","version":2,"created":false}))
    );
    let (error, list) = world.call("list_emotes", json!({})).await;
    assert!(!error);
    assert_eq!(
        (list["drawable"].clone(), list["clips"].clone()),
        (json!(true), json!([]))
    );
    assert_eq!(
        list["emotes"].as_array().unwrap().len(),
        echo_screen_server::BUILTIN_EMOTES.len() + 1
    );
    assert_eq!(list["emotes"][0]["name"], "happy");
    assert_eq!(
        list["emotes"][echo_screen_server::BUILTIN_EMOTES.len()],
        json!({"name":"shrug","description":"Palms up: I don't know.","version":2,"builtin":false,
            "overridden":false})
    );
    let (error, found) = world.call("get_emote", json!({"name":"shrug","version":1})).await;
    assert!(!error);
    assert_eq!(
        (found["version"].clone(), found["versions"].clone()),
        (json!(1), json!([1, 2]))
    );
    assert_eq!(found["emote"]["keyframes"][1]["bones"]["head"], json!([0.0, 0.0, 8.0]));
    let (error, shown) = world.call("show_emotion", json!({"name":"shrug"})).await;
    assert_eq!((error, shown["shown"].clone()), (false, json!("shrug")));
    assert!(matches!(world.states.try_recv().unwrap(), UiState::Emotion { name, .. } if name == "shrug"));
    assert_eq!(
        world.rows("emote.saved"),
        [
            json!({"name":"shrug","version":1,"created":true,"keyframes":3}),
            json!({"name":"shrug","version":2,"created":false,"keyframes":3}),
        ]
    );
    // Any other name is not a face tool.
    assert!(world.faces.call_tool("end_session", &json!({})).await.is_none());
}

#[tokio::test]
async fn t2_show_emotion_skips_a_library_emote_a_clip_pack_cannot_draw() {
    let mut world = world(&["angry"], false, true);
    world.call("save_emote", json!({"emote":shrug(8)})).await;
    assert_eq!(world.call("list_emotes", json!({})).await.1["drawable"], false);
    for (name, expected) in [
        ("shrug", (false, json!({"skipped":"shrug","reason":"no_art"}))),
        // Known to the library as a built-in, but the pack has no clip.
        ("sleepy", (false, json!({"skipped":"sleepy","reason":"no_art"}))),
        ("nope", (true, json!({"error":"unknown_emotion"}))),
        ("", (true, json!({"error":"unknown_emotion"}))),
    ] {
        assert_eq!(
            world.call("show_emotion", json!({ "name": name })).await,
            expected,
            "{name}"
        );
    }
    assert!(world.states.try_recv().is_err());
    assert!(!world.call("show_emotion", json!({"name":"angry"})).await.0);
    assert!(world.states.try_recv().is_ok());
}

#[tokio::test]
async fn t2_emote_tools_refuse_by_field_and_reason_and_the_call_goes_on() {
    let world = world(&[], true, true);
    let mut broken = shrug(81);
    broken["description"] = json!("a secret description");
    assert_eq!(
        world.call("save_emote", json!({ "emote": broken })).await,
        (
            true,
            json!({"error":"invalid_emote","field":"keyframes[1].bones.head[2]","reason":"out_of_range"})
        )
    );
    assert_eq!(
        world.rows("emote.refused"),
        [json!({"field":"keyframes[1].bones.head[2]","reason":"out_of_range"})]
    );
    assert!(!std::fs::read_to_string(&world.trace).unwrap().contains("secret"));
    for (tool, args) in [
        ("save_emote", json!({})),
        ("save_emote", json!({"emote":shrug(8),"also":1})),
        ("list_emotes", json!({"name":"x"})),
        ("get_emote", json!({"name":7})),
        ("get_emote", json!({"name":"shrug","version":-1})),
        ("remove_emote", json!({"name":"shrug","version":1})),
        ("remove_emote", json!("shrug")),
    ] {
        assert_eq!(
            world.call(tool, args.clone()).await,
            (true, json!({"error":"invalid_arguments"})),
            "{tool} {args}"
        );
    }
    for (tool, args, error) in [
        ("get_emote", json!({"name":"shrug"}), "unknown_emote"),
        ("get_emote", json!({"name":"happy","version":3}), "unknown_emote"),
        ("remove_emote", json!({"name":"shrug"}), "unknown_emote"),
        ("remove_emote", json!({"name":"happy"}), "builtin_emote"),
    ] {
        assert_eq!(
            world.call(tool, args).await,
            (true, json!({ "error": error })),
            "{tool}"
        );
    }
    // A refusal is only a tool result: the next save goes through.
    assert!(!world.call("save_emote", json!({"emote":shrug(8)})).await.0);
}

#[tokio::test]
async fn t2_remove_emote_restores_an_overridden_builtin() {
    let world = world(&[], true, true);
    let (_, happy) = world.call("get_emote", json!({"name":"happy"})).await;
    assert_eq!(
        (happy["version"].clone(), happy["versions"].clone()),
        (json!(0), json!([0]))
    );
    let mut mine = happy["emote"].clone();
    mine["description"] = json!("A bigger smile.");
    assert_eq!(
        world.call("save_emote", json!({ "emote": mine })).await,
        (false, json!({"saved":"happy","version":1,"created":true}))
    );
    let (_, list) = world.call("list_emotes", json!({})).await;
    assert_eq!(
        list["emotes"][0],
        json!({"name":"happy","description":"A bigger smile.","version":1,"builtin":true,"overridden":true})
    );
    assert_eq!(
        world.call("remove_emote", json!({"name":"happy"})).await,
        (false, json!({"removed":"happy","builtin_restored":true}))
    );
    assert_eq!(
        world.rows("emote.removed"),
        [json!({"name":"happy","builtin_restored":true})]
    );
    assert_eq!(world.call("get_emote", json!({"name":"happy"})).await.1["version"], 0);
}

#[tokio::test]
async fn t2_emote_tools_without_a_home_read_only_the_builtins() {
    let world = world(&[], true, false);
    let (_, list) = world.call("list_emotes", json!({})).await;
    assert_eq!(
        list["emotes"].as_array().unwrap().len(),
        echo_screen_server::BUILTIN_EMOTES.len()
    );
    assert_eq!(world.call("get_emote", json!({"name":"wink"})).await.1["version"], 0);
    for (tool, args) in [
        ("save_emote", json!({"emote":shrug(8)})),
        ("remove_emote", json!({"name":"wink"})),
    ] {
        assert_eq!(
            world.call(tool, args).await,
            (true, json!({"error":"library_unavailable"})),
            "{tool}"
        );
    }
}
