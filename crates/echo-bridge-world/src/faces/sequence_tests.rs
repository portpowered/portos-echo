//! T3: `show_emotion` `steps` shows each face at its turn until a later call
//! or a clear. The voice's own sequence starts with her voice, or after a
//! short wait, and tells her to say the words in time (owner, 2026-12-11).
use super::tests::{World, after, angry, face, ready, rows, world};
use super::*;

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
    // Every refusal is traced, never only told to the model.
    let refused: Vec<_> = rows(&world.trace, "emotion.refused")
        .iter()
        .map(|row| row["error"].clone())
        .collect();
    assert_eq!(refused.len(), 7);
    assert_eq!(refused[0], "unknown_emotion");
    assert_eq!(refused[1], "invalid_arguments");
    // A step the pack cannot draw skips the whole sequence, as one face would.
    let result = world
        .faces
        .call(&json!({"steps":[step("angry"), step("sleepy")]}))
        .await;
    assert_eq!(result.content, json!({"skipped":"sleepy","reason":"no_art"}));
    assert!(world.states.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn t3_a_sequence_past_twenty_seconds_plays_with_each_step_shortened_to_fit() {
    // Device, 2026-12-13: nine saved emotes at 3 s each (27 s) were refused as
    // `sequence_too_long`, untraced, and the screen showed nothing.
    let mut world = world();
    let names = [
        "happy",
        "sad",
        "angry",
        "surprised",
        "laughing",
        "love",
        "confused",
        "wink",
        "happy",
    ];
    let steps: Vec<_> = names
        .iter()
        .map(|name| json!({"name":name,"duration_ms":3000}))
        .collect();
    let result = world.faces.call(&json!({ "steps": steps })).await;
    assert!(!result.is_error);
    // 500 ms each, then the rest shared in proportion: 500 + 2500 * 15500 / 22500.
    assert_eq!(
        result.content,
        json!({"shown":names,"duration_ms":19_998,"capped":true})
    );
    assert_eq!(world.states.try_recv().unwrap(), face("happy"));
    after(2222).await;
    assert_eq!(world.states.try_recv().unwrap(), face("sad"));
    let shown = rows(&world.trace, "emotion.sequence")[0]["steps"].clone();
    assert!(shown.as_array().unwrap().iter().all(|step| step["duration_ms"] == 2222));
    // An uneven one keeps every step at least 500 ms and the whole within 20 s.
    let mut world = super::tests::world();
    let mut uneven = vec![json!({"name":"angry","duration_ms":8000}); 3];
    uneven.extend(vec![json!({"name":"sad","duration_ms":500}); 9]);
    let result = world.faces.call(&json!({ "steps": uneven })).await;
    assert_eq!(world.states.try_recv().unwrap(), angry());
    let total = result.content["duration_ms"].as_u64().unwrap();
    assert!(total <= 20_000 && total > 19_990, "{total}");
    let durations: Vec<_> = rows(&world.trace, "emotion.sequence")[0]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["duration_ms"].as_u64().unwrap())
        .collect();
    assert_eq!(durations[0], 5166);
    assert_eq!(durations[11], 500);
}

/// The voice's own `steps`: nothing shows until she starts a word.
async fn voiced(world: &World) -> String {
    let faces = world.faces.clone().voiced(echo_config::LiveProtocol::Realtime);
    let steps = r#"{"steps":[{"name":"angry","duration_ms":1000},{"name":"sad","duration_ms":1000}]}"#;
    let result = faces.direct(steps).await;
    after(0).await;
    result
}

#[tokio::test(start_paused = true)]
async fn t3_a_voiced_sequence_follows_her_voice_one_face_per_word() {
    let mut world = world();
    let result = voiced(&world).await;
    let next = json!({"shown":["angry","sad"],"duration_ms":2000,"capped":false,"next":SEQUENCE_NEXT});
    assert_eq!(result, next.to_string());
    assert!(SEQUENCE_NEXT.contains("each next one with your next word after a pause"));
    after(600).await;
    assert!(world.states.try_recv().is_err());
    world.presentation.spoke();
    after(0).await;
    assert_eq!(world.states.try_recv().unwrap(), angry());
    // Past its duration, the face holds for her next word.
    after(1500).await;
    assert!(world.states.try_recv().is_err());
    world.presentation.spoke();
    after(0).await;
    assert_eq!(world.states.try_recv().unwrap(), face("sad"));
    let sequence = &rows(&world.trace, "emotion.sequence")[0];
    assert_eq!(
        (&sequence["voice"], &sequence["waited_ms"]),
        (&json!(true), &json!(600))
    );
    let shown: Vec<_> = rows(&world.trace, "emotion.shown")
        .iter()
        .map(|row| (row["at_ms"].clone(), row["voice"].clone()))
        .collect();
    assert_eq!(shown, [(json!(0), json!(true)), (json!(1500), json!(true))]);
}

#[tokio::test(start_paused = true)]
async fn t3_a_voiced_sequence_without_her_voice_goes_on_after_each_wait() {
    let mut world = world();
    voiced(&world).await;
    after(1999).await;
    assert!(world.states.try_recv().is_err());
    after(1).await;
    assert_eq!(world.states.try_recv().unwrap(), angry());
    // Its duration and the wait for her voice: 1000 + 2000 ms.
    after(2999).await;
    assert!(world.states.try_recv().is_err());
    after(1).await;
    assert_eq!(world.states.try_recv().unwrap(), face("sad"));
    let sequence = &rows(&world.trace, "emotion.sequence")[0];
    assert_eq!(
        (&sequence["voice"], &sequence["waited_ms"]),
        (&json!(false), &json!(2000))
    );
    let shown: Vec<_> = rows(&world.trace, "emotion.shown")
        .iter()
        .map(|row| (row["at_ms"].clone(), row["voice"].clone()))
        .collect();
    assert_eq!(shown, [(json!(0), json!(false)), (json!(3000), json!(false))]);
    // A clear while it waits means it never starts.
    let mut world = super::tests::world();
    voiced(&world).await;
    assert!(world.faces.clear());
    while world.states.try_recv().is_ok() {}
    after(2000).await;
    assert!(world.states.try_recv().is_err());
    assert_eq!(rows(&world.trace, "emotion.shown"), Vec::<Value>::new());
}
