//! Long content (MCP connections Task 14): `screen_control` pages a surface by
//! voice, one panel height per call (the page scrolls by its own height), and
//! a scroll by touch keeps the surface open.
use super::*;

fn page() -> Value {
    json!([{"version":"1.0","createSurface":{"surfaceId":"page","catalogId":BASIC,"components":[
        {"id":"root","component":"Column","children":["h","p"]},
        {"id":"h","component":"Text","variant":"h1","text":"Plan"},
        {"id":"p","component":"Text","text":"A long page of synthetic words."}]}}])
}

#[tokio::test]
async fn screen_control_scrolls_panel_by_one_height() {
    let world = world(300).await;
    let control = |action: &'static str| {
        let a2ui = world.a2ui.clone();
        async move {
            let result = a2ui
                .call_tool(tools::CONTROL, &json!({ "action": action }))
                .await
                .unwrap();
            (result.content, result.is_error)
        }
    };
    let (none, failed) = control("scroll_down").await;
    assert_eq!((none["error"].clone(), failed), (json!("no_surface"), true));
    let (_, failed) = world.render(page()).await;
    assert!(!failed);
    let down = json!({"surface_id":"page","sent":"surface.scrollDown"});
    assert_eq!(control("scroll_down").await, (down, false));
    let up = json!({"surface_id":"page","sent":"surface.scrollUp"});
    assert_eq!(control("scroll_up").await, (up, false));
    let (wrong, failed) = control("scroll_sideways").await;
    assert_eq!((wrong["error"].clone(), failed), (json!("arguments"), true));
    assert!(wrong["detail"].as_str().unwrap().ends_with("scroll_down, scroll_up"));
    let calls: Vec<_> = world
        .rows("a2ui.sent")
        .iter()
        .filter(|row| row["kind"] == "callRendererFunction")
        .map(|row| row["surface_id"].clone())
        .collect();
    assert_eq!(calls, [json!("page"), json!("page")], "one renderer call per scroll");
    let controls: Vec<_> = world
        .rows("screen_control")
        .iter()
        .map(|row| row["action"].clone())
        .collect();
    assert_eq!(
        controls,
        [json!("scroll_down"), json!("scroll_down"), json!("scroll_up")]
    );
    let spec = world
        .a2ui
        .specs()
        .into_iter()
        .find(|spec| spec.name == tools::CONTROL)
        .unwrap();
    let actions = spec.input_schema["properties"]["action"]["enum"]
        .as_array()
        .cloned()
        .unwrap();
    assert_eq!(actions[5..], [json!("scroll_down"), json!("scroll_up")]);
}

#[tokio::test(start_paused = true)]
async fn a_scroll_by_touch_restarts_the_idle_time() {
    let world = world(2).await;
    let (sender, messages) = mpsc::channel(4);
    let task = tokio::spawn(world.a2ui.clone().run(messages));
    world.render(page()).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    sender.send(action("echo.scroll", "page", &json!({}))).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(world.replay().await.len(), 1, "a scroll restarts the idle time");
    let routed = world.rows("a2ui.action");
    assert_eq!(
        (routed[0]["name"].clone(), routed[0]["routed"].clone()),
        (json!("echo.scroll"), json!("bridge"))
    );
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(world.replay().await, Vec::<Value>::new());
    let last = world.rows("a2ui.surface").last().cloned().unwrap();
    assert_eq!(
        (last["op"].clone(), last["reason"].clone()),
        (json!("deleted"), json!("idle"))
    );
    task.abort();
}
