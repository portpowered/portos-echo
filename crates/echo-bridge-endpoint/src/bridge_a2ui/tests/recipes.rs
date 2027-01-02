//! The `echo-screen` skill's recipes for connected-service content (MCP
//! connections Task 15) are what `screen_render` takes: each worked JSON block
//! renders as written. The render-snapshot suite draws the same blocks.
use super::*;

/// The fenced JSON blocks of the recipes, in order.
fn recipes() -> Vec<Value> {
    skill::RECIPES
        .split("```json\n")
        .skip(1)
        .map(|block| serde_json::from_str(block.split("\n```").next().unwrap()).unwrap())
        .collect()
}

#[tokio::test]
async fn every_recipe_renders_as_written() {
    let recipes = recipes();
    assert_eq!(
        recipes.len(),
        5,
        "top items, email list, one email, a page and an agenda"
    );
    let world = world(300).await;
    for recipe in recipes {
        let id = recipe[0]["createSurface"]["surfaceId"].clone();
        let (content, failed) = world.render(recipe).await;
        assert_eq!((content, failed), (json!({ "surface_id": id }), false));
    }
    let body = world.a2ui.skill().body;
    assert!(body.contains("### Top items") && body.contains("### Email list") && body.contains("### Agenda"));
}

/// A title may replace an open surface. Exercise the two JSON blocks in the
/// same skill the runner reads, including the raw video id on page replay.
#[tokio::test]
async fn the_youtube_recipe_searches_for_video_and_opens_a_controllable_player() {
    let world = world(300).await;
    world.render(gallery("pandas")).await;
    let skill = world.a2ui.call_skill().await;
    assert!(
        skill
            .runner
            .contains("A request to play a title or topic starts new media")
    );
    assert!(skill.voice.contains("bare play and resume are about the screen"));
    let video = skill.body.split_once("## WebVideo\n").unwrap().1;
    let mut blocks = video
        .split("```json\n")
        .skip(1)
        .map(|block| serde_json::from_str::<Value>(block.split_once("\n```").unwrap().0).unwrap());
    assert!(video.contains(r#"{"query":{"interfaces":{"has":"media-search"}}}"#));
    assert!(video.contains("media-search/search-media"));
    assert!(video.contains("results[].message.body.tracks[]"));
    assert_eq!(
        blocks.next().unwrap(),
        json!({"query":"<title or topic>","type":"video","maxResults":3})
    );
    let rendered = world.render(blocks.next().unwrap()).await;
    assert_eq!(rendered, (json!({"surface_id":"clip"}), false));
    let replay = world.replay().await;
    assert_eq!(replay.len(), 1);
    let player = &replay[0]["createSurface"]["components"][0];
    assert_eq!(player["component"], "WebVideo");
    assert_eq!(player["provider"], "youtube");
    assert_eq!(player["videoId"], "synthetic01");
    assert_eq!(player["autoplay"], true);
    for (action, state) in [("pause", "paused"), ("play", "playing")] {
        let result = world
            .a2ui
            .call_tool(tools::CONTROL, &json!({"action":action}))
            .await
            .unwrap();
        assert!(!result.is_error);
        assert_eq!(result.content["surface_id"], "clip");
        assert_eq!(result.content["media"], state);
    }
}

/// A short list asks for the side slot (owner 2026-12-05); the whole-screen
/// recipes ask for the whole screen, and the bridge traces what each asked.
#[tokio::test]
async fn the_top_items_recipe_asks_for_the_side_and_the_others_for_the_whole_screen() {
    let world = world(300).await;
    let mut asked = Vec::new();
    for recipe in recipes() {
        world.render(recipe).await;
        let created = world.rows("a2ui.surface");
        let row = created.iter().rfind(|row| row["op"] == "created").unwrap();
        asked.push((row["surface_id"].clone(), row["placement"].clone()));
    }
    assert_eq!(
        asked,
        [
            (json!("top"), json!("side")),
            (json!("mail"), json!("full")),
            (json!("email"), json!("full")),
            (json!("page"), json!("full")),
            (json!("agenda"), json!("full")),
        ]
    );
}

/// An answer no voice spoke is shown as a page of its paragraphs, on the whole
/// screen, and the trace keeps only its structure.
#[tokio::test]
async fn an_unspoken_answer_is_shown_as_a_page_of_its_paragraphs() {
    let world = world(300).await;
    assert!(
        world
            .a2ui
            .show_answer("First synthetic paragraph.\n\n  Second one.  \n")
            .await
    );
    let shown = world.a2ui.shown().await.unwrap();
    let texts: Vec<&str> = shown
        .components
        .iter()
        .filter_map(|component| component["text"].as_str())
        .collect();
    assert_eq!(
        (shown.id.as_str(), texts),
        ("answer", vec!["First synthetic paragraph.", "Second one."])
    );
    let created = world
        .rows("a2ui.surface")
        .into_iter()
        .rfind(|row| row["op"] == "created")
        .unwrap();
    assert_eq!(created["placement"], "full");
    assert!(!std::fs::read_to_string(&world.trace).unwrap().contains("synthetic"));
}
