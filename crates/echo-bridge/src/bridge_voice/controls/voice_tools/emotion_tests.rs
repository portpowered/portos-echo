//! T3: `show_emotion` is offered with a served screen, projects a face the
//! pack draws through the presentation, skips a face the pack has no clip
//! for, refuses what it cannot show as a tool error, clamps its duration and
//! traces the name with the duration asked for and the one shown. A call with
//! `steps` shows each face at its turn until a later call or a clear.
use super::*;
use echo_agent_api::ToolHost;
use echo_config::{BridgeConfig, ScreenConfig};
use echo_screen_contract::UiState;
use std::sync::Arc;
use tokio::sync::mpsc;

struct World {
    faces: Faces,
    presentation: Presentation,
    states: mpsc::Receiver<UiState>,
    trace: std::path::PathBuf,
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

fn world() -> World {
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

fn rows(trace: &std::path::Path, event: &str) -> Vec<Value> {
    std::fs::read_to_string(trace)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == event)
        .collect()
}

fn angry() -> UiState {
    face("angry")
}

fn face(name: &str) -> UiState {
    UiState::Emotion {
        name: name.into(),
        frame_ms: 0,
        frames: vec![],
    }
}

/// Paused time moves to `ms` later; the sequence's timer task gets to run.
async fn after(ms: u64) {
    tokio::time::advance(Duration::from_millis(ms)).await;
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
}

fn ready() -> UiState {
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
                    "description":"Instead of name: faces shown one after another, such as counting on her fingers or a short routine. Pick the emote for each step and how long it shows, 500 to 8000 ms; at most 20000 ms in all. A later call stops the rest.",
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
async fn t3_show_emotion_steps_show_each_face_at_its_turn() {
    // Owner, 2026-12-11: the agent picks a face for each step and times it.
    let mut world = world();
    let steps = json!({"steps":[
        {"name":"angry","duration_ms":1000},{"name":"sad","duration_ms":700},{"name":"happy","duration_ms":60_000}]});
    let result = world.faces.call(&steps).await;
    assert_eq!(
        result.content,
        json!({"shown":["angry","sad","happy"],"duration_ms":9700,"capped":true})
    );
    assert_eq!(world.states.try_recv().unwrap(), angry());
    after(999).await;
    assert!(world.states.try_recv().is_err());
    after(1).await;
    // The next step replaces the face before its own deadline: no drop between.
    world.presentation.expire_emotion().unwrap();
    assert_eq!(world.states.try_recv().unwrap(), face("sad"));
    assert!(world.states.try_recv().is_err());
    after(700).await;
    assert_eq!(world.states.try_recv().unwrap(), face("happy"));
    after(7999).await;
    world.presentation.expire_emotion().unwrap();
    assert!(world.states.try_recv().is_err());
    after(1).await;
    world.presentation.expire_emotion().unwrap();
    assert_eq!(world.states.try_recv().unwrap(), ready());
    let shown: Vec<_> = rows(&world.trace, "emotion.shown")
        .iter()
        .map(|row| {
            json!([
                row["name"],
                row["step"],
                row["at_ms"],
                row["duration_ms"],
                row["requested_ms"]
            ])
        })
        .collect();
    assert_eq!(
        shown,
        [
            json!(["angry", 0, 0, 1000, 1000]),
            json!(["sad", 1, 1000, 700, 700]),
            json!(["happy", 2, 1700, 8000, 60_000]),
        ]
    );
    assert_eq!(
        rows(&world.trace, "emotion.sequence")[0]["steps"],
        json!([{"name":"angry","duration_ms":1000},{"name":"sad","duration_ms":700},{"name":"happy","duration_ms":8000}])
    );
}

#[tokio::test(start_paused = true)]
async fn t3_a_later_call_or_a_clear_stops_the_rest_of_a_sequence() {
    let steps = json!({"steps":[{"name":"angry","duration_ms":1000},{"name":"sad","duration_ms":1000}]});
    for later in ["call", "clear"] {
        let mut world = world();
        world.faces.call(&steps).await;
        assert_eq!(world.states.try_recv().unwrap(), angry());
        after(500).await;
        if later == "call" {
            world.faces.call(&json!({"name":"happy"})).await;
            assert_eq!(world.states.try_recv().unwrap(), face("happy"));
        } else {
            assert!(world.faces.clear());
            assert_eq!(world.states.try_recv().unwrap(), ready());
        }
        after(1000).await;
        assert!(world.states.try_recv().is_err(), "{later}");
        assert!(
            rows(&world.trace, "emotion.shown")
                .iter()
                .all(|row| row["name"] != "sad")
        );
    }
}

#[tokio::test(start_paused = true)]
async fn t3_show_emotion_refuses_a_bad_sequence_before_any_face() {
    let mut world = world();
    let step = |name: &str| json!({"name":name,"duration_ms":1000});
    for (args, error) in [
        (json!({"steps":[step("angry"), step("smug")]}), "unknown_emotion"),
        (
            json!({"steps":[step("angry"), {"name":"sad","duration_ms":8000}, {"name":"happy","duration_ms":8000}, {"name":"love","duration_ms":8000}]}),
            "sequence_too_long",
        ),
        (json!({"steps":[step("angry")]}), "invalid_arguments"),
        (json!({"steps":vec![step("angry"); 13]}), "invalid_arguments"),
        (json!({"steps":[step("angry"), {"name":"sad"}]}), "invalid_arguments"),
        (
            json!({"steps":[step("angry"), step("sad")],"name":"happy"}),
            "invalid_arguments",
        ),
        (
            json!({"steps":[step("angry"), step("sad")],"duration_ms":1000}),
            "invalid_arguments",
        ),
        (json!({"steps":"angry"}), "invalid_arguments"),
    ] {
        let result = world.faces.call(&args).await;
        assert!(result.is_error, "{args}");
        assert_eq!(result.content, json!({ "error": error }), "{args}");
    }
    assert!(world.states.try_recv().is_err());
    // A step the pack cannot draw skips the whole sequence, as one face would.
    let result = world
        .faces
        .call(&json!({"steps":[step("angry"), step("sleepy")]}))
        .await;
    assert_eq!(result.content, json!({"skipped":"sleepy","reason":"no_art"}));
    assert!(world.states.try_recv().is_err());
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

async fn served_screen(directory: &std::path::Path) -> Screen {
    let token = directory.join("pairing");
    std::fs::write(&token, "synthetic-screen-pair").unwrap();
    Screen::bind(Some(&ScreenConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        pairing_token_file: token,
        packs: Vec::new(),
        mouth_delay_ms: 200,
        captions: true,
        caption_readings: echo_config::CaptionReadings::Auto,
        caption_linger_ms: 2500,
        surface_idle_seconds: 300,
        clock: true,
    }))
    .await
    .unwrap()
}

#[tokio::test]
async fn t3_show_emotion_is_offered_and_routed_only_with_a_served_screen() {
    let root = tempfile::tempdir().unwrap();
    let text = include_str!("../../../../../../examples/bridge.example.toml");
    let mut config = BridgeConfig::from_toml_str(text).unwrap();
    config.mcp.server.clear();
    let trace_path = root.path().join("trace");
    let mut trace = Trace::open(&trace_path, "api_key").unwrap();
    for served in [false, true] {
        let mut screen = if served {
            served_screen(root.path()).await
        } else {
            Screen::bind(None).await.unwrap()
        };
        let mut tools = Tools::new(&config, Arc::new(|| 0));
        tools.open(&config, &screen, &mut trace, None).await.unwrap();
        let catalog = tools.catalog().await.unwrap();
        let names: Vec<_> = catalog.tools().iter().map(|tool| tool.name.as_str()).collect();
        let mut expected = vec!["extend_session", "end_session"];
        expected.extend(served.then_some(TOOLS).into_iter().flatten());
        expected.extend(["play_audio", "stop_audio", "upload_file"]);
        assert_eq!(names, expected);
        let (mut runner, mut voice) = (String::from("runner"), String::from("voice"));
        tools.append_guidance(&mut runner, &mut voice);
        assert_eq!(runner.contains(echo_config::RUNNER_EMOTION_GUIDANCE), served);
        assert_eq!(voice.contains(echo_config::LIVE_EMOTION_GUIDANCE), served);
        let (session, _wiring) = tools.session_parts().unwrap();
        let result = session
            .call_tool("show_emotion", json!({"name":"surprised"}), "1:t1:u1:c")
            .await;
        if served {
            // No page has loaded a pack, so nothing draws the face.
            let result = result.unwrap();
            assert!(!result.is_error);
            assert_eq!(result.content, json!({"skipped":"surprised","reason":"no_art"}));
        } else {
            // A headless bridge has no such tool: the policy host refuses it.
            assert!(result.is_err());
        }
        tools.close().await;
        screen.close().await.unwrap();
    }
    assert_eq!(rows(&trace_path, "emotion.shown"), Vec::<Value>::new());
    let skipped: Vec<_> = rows(&trace_path, "emotion.skipped")
        .iter()
        .map(|row| (row["name"].clone(), row["reason"].clone()))
        .collect();
    assert_eq!(skipped, [(json!("surprised"), json!("no_art"))]);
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

/// T3: only a realtime (v2) voice gets `show_emotion` as its own tool, never
/// the library tools, and the guidance that calls it; GPT-Live delegates.
#[tokio::test]
async fn t3_only_a_realtime_voice_gets_show_emotion_and_its_guidance() {
    use echo_config::LiveProtocol;
    let root = tempfile::tempdir().unwrap();
    let text = include_str!("../../../../../../examples/bridge.example.toml");
    let mut config = BridgeConfig::from_toml_str(text).unwrap();
    config.mcp.server.clear();
    config.audit.log_dir = root.path().join("audit");
    let mut trace = Trace::open(&root.path().join("trace"), "api_key").unwrap();
    let mut screen = served_screen(root.path()).await;
    let spec = Faces::spec();
    let tool =
        json!({"type":"function","name":spec.name,"description":spec.description,"parameters":spec.input_schema});
    for protocol in [LiveProtocol::Live, LiveProtocol::Realtime] {
        config.live.protocol = protocol;
        let realtime = protocol == LiveProtocol::Realtime;
        let mut tools = Tools::new(&config, Arc::new(|| 0));
        tools.open(&config, &screen, &mut trace, None).await.unwrap();
        let specs: Vec<_> = tools.client_tools().iter().map(|tool| tool.spec().clone()).collect();
        assert_eq!(specs, realtime.then(|| tool.clone()).into_iter().collect::<Vec<_>>());
        let (mut runner, mut voice) = (String::new(), String::new());
        tools.append_guidance(&mut runner, &mut voice);
        assert!(runner.contains(echo_config::RUNNER_EMOTION_GUIDANCE));
        assert_eq!(voice.contains(echo_config::REALTIME_EMOTION_GUIDANCE), realtime);
        assert_eq!(voice.contains(echo_config::LIVE_EMOTION_GUIDANCE), !realtime);
        tools.close().await;
    }
    screen.close().await.unwrap();
}
