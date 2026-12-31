//! T3: faces from a GPT-Live or Live API voice's words show when the cue's words are
//! heard on the playout clock, hold and rest their time, give way to a face
//! asked for, never come on a realtime voice, and leave her words out of the
//! trace. The cue table itself is tested in `cues.rs`.
use super::*;
use crate::faces::tests::{World, after, face, ready, rows, world};
use echo_screen_contract::UiState;
use serde_json::Value;

fn live(world: &World) -> Option<TranscriptTask> {
    for_voice(Some(world.faces.clone()), LiveProtocol::Live, true)
}

/// Her whole utterance `text` arrives before its audio; then `frames` of
/// audio are handed at once, the last heard 20·`frames` ms from now, so the
/// utterance's frame f is heard 20·f ms from now.
async fn say(text: &str, frames: u64) -> Position {
    let mut position = Position {
        generation: 1,
        ..Position::default()
    };
    mark(position, Mark::Reset(Reset::End));
    piece(position, text, true);
    (position.received, position.handed) = (frames, frames);
    (position.heard_ms, position.sent_ms) = (frames * FRAME_MS, 0);
    mark(position, Mark::Handed);
    after(0).await;
    position
}

/// Each row of `event` as its face, cue and skip reason.
fn faces(world: &World, event: &str) -> Vec<Value> {
    rows(&world.trace, event)
        .iter()
        .map(|row| json!([row["name"], row["cue"], row["reason"]]))
        .collect()
}

/// The trace's bytes hold none of her `words`.
fn text_free(world: &World, words: &[&str]) {
    let trace = std::fs::read_to_string(&world.trace).unwrap();
    for word in words {
        assert!(!trace.contains(word), "{word}: {trace}");
    }
}

fn next(world: &mut World) -> Option<UiState> {
    world.states.try_recv().ok()
}

#[tokio::test(start_paused = true)]
async fn t3_a_cue_shows_its_face_when_its_words_are_heard_and_a_cut_ends_it() {
    let mut world = world();
    let task = live(&world);
    scope(task, async {
        // "great" is the 14th character: 13 × 67 ms = 871 ms, frame 43, heard at 860 ms.
        let mut position = say("Okay, that's great news.", 500).await;
        after(859).await;
        assert_eq!(next(&mut world), None);
        after(1).await;
        assert_eq!(next(&mut world), Some(face("happy")));
        // A barge-in cuts the reply: the face ends and the screen listens.
        position.generation = 2;
        mark(position, Mark::Reset(Reset::Cut));
        after(0).await;
        assert_eq!(next(&mut world), Some(ready()));
    })
    .await;
    assert_eq!(faces(&world, "emotion.auto"), [json!(["happy", "delight", null])]);
    text_free(&world, &["Okay", "great", "news"]);
}

#[tokio::test(start_paused = true)]
async fn t3_an_auto_face_holds_its_time_and_the_next_waits_its_gap() {
    let mut world = world();
    let task = live(&world);
    scope(task, async {
        // "Wow" at 0 ms, "great" at frame 40 (800 ms), "sorry" at frame 120 (2400 ms).
        say("Wow! That's great. And I am so very sorry.", 500).await;
        assert_eq!(next(&mut world), Some(face("surprised")));
        after(800).await;
        assert_eq!(next(&mut world), None);
        after(1199).await;
        world.presentation.expire_emotion().unwrap();
        assert_eq!(next(&mut world), None);
        after(1).await;
        world.presentation.expire_emotion().unwrap();
        assert_eq!(next(&mut world), Some(ready()));
        after(400).await;
        assert_eq!(next(&mut world), Some(face("sad")));
    })
    .await;
    assert_eq!(
        faces(&world, "emotion.auto"),
        [json!(["surprised", "surprise", null]), json!(["sad", "sorrow", null])]
    );
    assert_eq!(
        faces(&world, "emotion.auto_skipped"),
        [json!(["happy", "delight", "rate"])]
    );
    text_free(&world, &["Wow", "great", "sorry", "very"]);
}

#[tokio::test(start_paused = true)]
async fn t3_a_face_asked_for_wins_and_one_the_pack_cannot_draw_is_skipped() {
    let mut world = world();
    let shown = world.faces.call(&json!({"name":"angry","duration_ms":3000})).await;
    assert!(!shown.is_error);
    assert_eq!(next(&mut world), Some(face("angry")));
    let task = live(&world);
    scope(task, async {
        // "Hmm" at 0 ms (the test pack has no `thinking`), "great" at 860 ms.
        say("Hmm, okay, it's great.", 500).await;
        after(2000).await;
        assert_eq!(next(&mut world), None);
    })
    .await;
    assert_eq!(faces(&world, "emotion.auto"), Vec::<Value>::new());
    assert_eq!(
        faces(&world, "emotion.auto_skipped"),
        [
            json!(["thinking", "ponder", "no_art"]),
            json!(["happy", "delight", "explicit"])
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn t3_a_realtime_voice_or_the_setting_off_shows_no_auto_face() {
    let mut world = world();
    let faces = || Some(world.faces.clone());
    assert!(for_voice(faces(), LiveProtocol::Realtime, true).is_none());
    assert!(for_voice(faces(), LiveProtocol::Live, false).is_none());
    assert!(for_voice(None, LiveProtocol::Live, true).is_none());
    assert!(for_voice(faces(), LiveProtocol::LiveApi, false).is_none());
    let task = for_voice(faces(), LiveProtocol::Realtime, true);
    scope(task, async {
        say("Wow! That's great.", 500).await;
        after(5000).await;
    })
    .await;
    assert_eq!(next(&mut world), None);
    assert_eq!(rows(&world.trace, "emotion.auto"), Vec::<Value>::new());
    assert_eq!(rows(&world.trace, "emotion.auto_skipped"), Vec::<Value>::new());
}

#[tokio::test(start_paused = true)]
async fn t3_a_cue_past_the_replys_audio_never_shows() {
    let mut world = world();
    let task = live(&world);
    scope(task, async {
        // Only 400 ms of audio: "great" (frame 43) is never heard, and the
        // next reply's audio does not bring it.
        let mut position = say("Okay, that's great news.", 20).await;
        mark(position, Mark::Settled);
        after(1000).await;
        // Frame 43 of this audio would be heard 3000 - 57 × 20 = 1860 ms on.
        (position.received, position.handed, position.heard_ms) = (100, 100, 3000);
        mark(position, Mark::Handed);
        after(1860).await;
        after(1140).await;
    })
    .await;
    assert_eq!(next(&mut world), None);
    assert_eq!(rows(&world.trace, "emotion.auto"), Vec::<Value>::new());
    assert_eq!(rows(&world.trace, "emotion.auto_skipped"), Vec::<Value>::new());
}
