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
    assert_eq!(recipes.len(), 4, "email list, one email, a page and an agenda");
    let world = world(300).await;
    for recipe in recipes {
        let id = recipe[0]["createSurface"]["surfaceId"].clone();
        let (content, failed) = world.render(recipe).await;
        assert_eq!((content, failed), (json!({ "surface_id": id }), false));
    }
    let body = world.a2ui.skill().body;
    assert!(body.contains("### Email list") && body.contains("### Agenda"));
}
