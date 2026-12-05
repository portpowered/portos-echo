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
