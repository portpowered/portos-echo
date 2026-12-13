//! T3: `show_emotion` projects a face the
//! pack draws through the presentation, skips a face the pack has no clip
//! for, refuses what it cannot show as a tool error, clamps its duration and
//! traces the name with the duration asked for and the one shown. A call
//! with `steps` is tested in `sequence_tests.rs`; that it is offered only
//! with a served screen, in echo-bridge's `voice_tools/emotion_tests.rs`.
use super::*;
use echo_screen_contract::UiState;
use tokio::sync::mpsc;

pub(super) struct World {
    pub(super) faces: Faces,
    pub(super) presentation: Presentation,
    pub(super) states: mpsc::Receiver<UiState>,
    pub(super) trace: std::path::PathBuf,
    _root: tempfile::TempDir,
}

/// Every face but `sleepy` and `thinking` has a clip in the test pack.
const DRAWN: &[&str] = &[
    "happy",
    "sad",
    "angry",
    "surprised",
    "laughing",
    "love",
    "confused",
    "wink",
];

pub(super) fn world() -> World {
    let root = tempfile::tempdir().unwrap();
    let trace = root.path().join("trace");
    let (send, states) = mpsc::channel(8);
    let presentation = Presentation::new(Some(send));
    let faces = Faces::new(
        presentation.clone(),
        Trace::open(&trace, "api_key").unwrap(),
        Art::Drawn(DRAWN),
    );
    World {
        faces,
        presentation,
        states,
        trace,
        _root: root,
    }
}

pub(super) fn rows(trace: &std::path::Path, event: &str) -> Vec<Value> {
    std::fs::read_to_string(trace)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == event)
        .collect()
}

pub(super) fn angry() -> UiState {
    face("angry")
}

pub(super) fn face(name: &str) -> UiState {
    UiState::Emotion {
        name: name.into(),
        frame_ms: 0,
        frames: vec![],
    }
}

/// Paused time moves to `ms` later; the sequence's timer task gets to run.
pub(super) async fn after(ms: u64) {
    tokio::time::advance(Duration::from_millis(ms)).await;
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
}

pub(super) fn ready() -> UiState {
    UiState::Ready {
        message: "Ready".into(),
    }
}

#[test]
fn t3_show_emotion_spec_names_any_emote_and_bounds_the_duration() {
    let spec = Faces::spec();
    assert_eq!(spec.name, "show_emotion");
    assert_eq!(
        spec.input_schema,
        json!({"type":"object","properties":{
                "name":{"type":"string","description":"An emote's name. Built in: happy, sad, angry, surprised, laughing, love, confused, sleepy, wink, thinking, wave, nod, shake_head, thumbs_up, one, two, three, four, five, six, seven, eight, nine, ten, rock, paper, scissors, middle_finger. list_emotes also lists those saved on this Echo."},
                "duration_ms":{"type":"integer","minimum":500,"maximum":8000,
                    "description":"Milliseconds the face shows, 500 to 8000; default 4000."},
                "steps":{"type":"array","minItems":2,"maxItems":12,
                    "description":"Instead of name: faces shown one after another, such as counting on her fingers or a short routine. Pick the emote for each step and how long it shows, 500 to 8000 ms; up to 20000 ms in all; a longer sequence still plays, each step shortened to fit. A later call stops the rest.",
                    "items":{"type":"object","properties":{
                            "name":{"type":"string","description":"An emote's name, as for name."},
                            "duration_ms":{"type":"integer","minimum":500,"maximum":8000}},
                        "required":["name","duration_ms"],"additionalProperties":false}}},
            "additionalProperties":false})
    );
    let names: Vec<_> = Faces::specs().map(|spec| spec.name).collect();
    assert_eq!(names, TOOLS);
    assert_eq!(
        TOOLS,
        ["show_emotion", "list_emotes", "get_emote", "save_emote", "remove_emote"]
    );
}

#[tokio::test(start_paused = true)]
async fn t3_show_emotion_projects_the_named_face_until_its_deadline() {
    let mut world = world();
    let result = world.faces.call(&json!({"name":"angry"})).await;
    assert!(!result.is_error);
    assert_eq!(
        result.content,
        json!({"shown":"angry","duration_ms":4000,"capped":false})
    );
    assert_eq!(world.states.try_recv().unwrap(), angry());
    tokio::time::advance(Duration::from_millis(3999)).await;
    world.presentation.expire_emotion().unwrap();
    assert!(world.states.try_recv().is_err());
    tokio::time::advance(Duration::from_millis(1)).await;
    world.presentation.expire_emotion().unwrap();
    // The face ends at its deadline and the screen returns to what it showed.
    assert_eq!(world.states.try_recv().unwrap(), ready());
    assert!(world.states.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn t3_show_emotion_refuses_unknown_and_malformed_calls_and_the_call_goes_on() {
    let mut world = world();
    for (args, error) in [
        (json!({"name":"smug"}), "unknown_emotion"),
        (json!({"name":"Angry"}), "unknown_emotion"),
        (json!({"name":""}), "unknown_emotion"),
        (json!({}), "invalid_arguments"),
        (json!({"name":7}), "invalid_arguments"),
        (json!({"name":"angry","duration_ms":1.5}), "invalid_arguments"),
        (json!({"name":"angry","duration_ms":-1}), "invalid_arguments"),
        (json!({"name":"angry","colour":"red"}), "invalid_arguments"),
        (json!("angry"), "invalid_arguments"),
    ] {
        let result = world.faces.call(&args).await;
        assert!(result.is_error, "{args}");
        assert_eq!(result.content, json!({ "error": error }), "{args}");
    }
    assert!(world.states.try_recv().is_err());
    assert_eq!(rows(&world.trace, "emotion.shown"), Vec::<Value>::new());
    // A refusal is only a tool result: the next call on the same faces shows.
    let result = world.faces.call(&json!({"name":"angry"})).await;
    assert!(!result.is_error);
    assert_eq!(world.states.try_recv().unwrap(), angry());
}

#[tokio::test(start_paused = true)]
async fn t3_show_emotion_clamps_its_duration_into_the_cap() {
    for (requested, duration, capped) in [(60_000, 8_000, true), (10, 500, true), (8_000, 8_000, false)] {
        let mut world = world();
        let result = world.faces.call(&json!({"name":"angry","duration_ms":requested})).await;
        assert_eq!(
            result.content,
            json!({"shown":"angry","duration_ms":duration,"capped":capped})
        );
        assert_eq!(world.states.try_recv().unwrap(), angry());
        tokio::time::advance(Duration::from_millis(duration - 1)).await;
        world.presentation.expire_emotion().unwrap();
        assert!(world.states.try_recv().is_err(), "{requested}");
        tokio::time::advance(Duration::from_millis(1)).await;
        world.presentation.expire_emotion().unwrap();
        assert_eq!(world.states.try_recv().unwrap(), ready(), "{requested}");
    }
}

#[tokio::test(start_paused = true)]
async fn t3_show_emotion_traces_the_name_and_how_long_it_was_asked_for() {
    // Device, 2026-12-05: a face asked for 8 s was gone within 6 s, and the
    // row could not say whether the call asked for 8000 ms or for nothing.
    let world = world();
    world.faces.call(&json!({"name":"wink","duration_ms":3000})).await;
    world.faces.call(&json!({"name":"angry"})).await;
    world.faces.call(&json!({"name":"sad","duration_ms":60_000})).await;
    let rows = rows(&world.trace, "emotion.shown");
    let fields =
        |row: &Value| json!({"name":row["name"],"duration_ms":row["duration_ms"],"requested_ms":row["requested_ms"]});
    assert_eq!(
        rows[0],
        json!({"event":"emotion.shown","elapsed_ms":rows[0]["elapsed_ms"],
            "provider_auth_mode":"api_key","name":"wink","duration_ms":3000,"requested_ms":3000})
    );
    assert_eq!(
        rows.iter().map(fields).collect::<Vec<_>>(),
        [
            json!({"name":"wink","duration_ms":3000,"requested_ms":3000}),
            // No duration in the call: the default, and the row says so.
            json!({"name":"angry","duration_ms":4000,"requested_ms":null}),
            json!({"name":"sad","duration_ms":8000,"requested_ms":60_000}),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn t3_show_emotion_skips_a_muted_screen_without_an_error() {
    let mut world = world();
    world.presentation.muted(true).unwrap();
    while world.states.try_recv().is_ok() {}
    let result = world.faces.call(&json!({"name":"angry"})).await;
    assert!(!result.is_error);
    assert_eq!(result.content, json!({"skipped":"angry","reason":"screen_busy"}));
    assert!(world.states.try_recv().is_err());
    assert_eq!(rows(&world.trace, "emotion.shown"), Vec::<Value>::new());
    assert_eq!(rows(&world.trace, "emotion.skipped")[0]["reason"], "screen_busy");
}

#[tokio::test(start_paused = true)]
async fn t3_show_emotion_without_pack_art_keeps_the_packs_face_and_draws_no_text() {
    let mut world = world();
    let result = world.faces.call(&json!({"name":"sleepy","duration_ms":3000})).await;
    // Not an error: the call goes on, and the screen keeps the pack's face.
    assert!(!result.is_error);
    assert_eq!(result.content, json!({"skipped":"sleepy","reason":"no_art"}));
    assert!(world.states.try_recv().is_err());
    assert_eq!(rows(&world.trace, "emotion.shown"), Vec::<Value>::new());
    let skipped = rows(&world.trace, "emotion.skipped");
    assert_eq!(
        skipped,
        [json!({"event":"emotion.skipped","elapsed_ms":skipped[0]["elapsed_ms"],
            "provider_auth_mode":"api_key","name":"sleepy","reason":"no_art"})]
    );
    // A face the pack draws still goes up, with no text frames.
    assert!(!world.faces.call(&json!({"name":"angry"})).await.is_error);
    assert_eq!(world.states.try_recv().unwrap(), angry());
}

/// T3: a realtime (v2) voice's own call (owner, 2026-12-08) runs as the
/// runner's does, traced first as `emotion.direct`; malformed arguments are
/// an error output, and the next call still shows. Each output says what the
/// reply after it holds: the rest of the turn, silence, or "couldn't".
#[tokio::test(start_paused = true)]
async fn t3_a_realtime_voice_shows_a_face_itself() {
    let mut world = world();
    let faces = world.faces.clone().voiced(echo_config::LiveProtocol::Realtime);
    let shown = faces.direct(r#"{"name":"angry","duration_ms":8000}"#).await;
    assert_eq!(
        shown,
        json!({"shown":"angry","duration_ms":8000,"capped":false,"next":SHOWN_NEXT}).to_string()
    );
    assert_eq!(world.states.try_recv().unwrap(), angry());
    assert_eq!(
        faces.direct("{angry").await,
        json!({"error":"invalid_arguments","next":NOT_SHOWN_NEXT}).to_string()
    );
    let skipped = json!({"skipped":"sleepy","reason":"no_art","next":NOT_SHOWN_NEXT}).to_string();
    assert_eq!(faces.direct(r#"{"name":"sleepy"}"#).await, skipped);
    assert!(SHOWN_NEXT.contains("answer out loud anything else the user asked"));
    assert!(SHOWN_NEXT.ends_with("call remain_silent and say nothing."));
    assert!(NOT_SHOWN_NEXT.contains("say briefly that you couldn't show it"));
    let direct: Vec<_> = rows(&world.trace, "emotion.direct")
        .iter()
        .map(|row| row["name"].clone())
        .collect();
    assert_eq!(direct, [json!("angry"), Value::Null, json!("sleepy")]);
    assert_eq!(rows(&world.trace, "emotion.shown").len(), 1);
    assert_eq!(rows(&world.trace, "emotion.skipped").len(), 1);
}
