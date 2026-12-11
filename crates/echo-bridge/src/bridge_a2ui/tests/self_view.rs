//! The camera self-view (plan Task 13): a `CameraView` on the surface or the
//! runner's `show_self_view` turns it on; a mute, the shutter or a full-screen
//! card takes it down.
use super::*;
use echo_camera::Shutter;
use echo_screen_contract::{Corner, SelfView, SelfViewSize};

const ECHO: &str = "urn:portos:echo:a2ui:catalog:v1";

/// A camera whose shutter the test moves.
fn camera(world: &World, state: Shutter) -> Arc<tokio::sync::watch::Sender<Shutter>> {
    let shutter = Arc::new(tokio::sync::watch::channel(state).0);
    let observed = shutter.clone();
    world.a2ui.attach_shutter(Arc::new(move || observed.subscribe()));
    shutter
}

fn shown(world: &World) -> Option<SelfView> {
    *world.a2ui.self_view().borrow()
}

fn view(corner: Corner, size: SelfViewSize) -> SelfView {
    SelfView {
        visible: true,
        corner,
        size,
    }
}

async fn show(world: &World, args: Value) -> (Value, bool) {
    let result = world.a2ui.call_tool("show_self_view", &args).await.unwrap();
    (result.content, result.is_error)
}

fn card(surface: &str, placement: &str, camera: bool) -> Value {
    let mut components = vec![json!({"id":"root","component":"Text","text":"Hello"})];
    if camera {
        components.push(json!({"id":"preview","component":"CameraView","@catalogId":ECHO,
            "corner":"top_left","size":"medium"}));
    }
    json!([{"version":"1.0","createSurface":{"surfaceId":surface,"catalogId":BASIC,
        "metadata":{"extensions":{"echo_placement":placement}},"components":components}}])
}

fn reasons(world: &World) -> Vec<(Value, Value)> {
    world
        .rows("screen.self_view")
        .iter()
        .map(|row| (row["visible"].clone(), row["reason"].clone()))
        .collect()
}

#[tokio::test]
async fn camera_view_component_sets_self_view() {
    let world = world(300).await;
    let _shutter = camera(&world, Shutter::Open);
    assert!(!world.render(card("selfie", "side", true)).await.1);
    assert_eq!(shown(&world), Some(view(Corner::TopLeft, SelfViewSize::Medium)));
    let row = world.rows("screen.self_view").pop().unwrap();
    assert_eq!(
        [&row["visible"], &row["corner"], &row["size"], &row["reason"]],
        [&json!(true), &json!("top_left"), &json!("medium"), &json!("surface")]
    );
    // The surface's corner wins over the tool's; closing it leaves the tool's.
    assert!(!show(&world, json!({"visible":true})).await.1);
    assert_eq!(shown(&world), Some(view(Corner::TopLeft, SelfViewSize::Medium)));
    world.a2ui.call_tool(CLOSE, &json!({})).await.unwrap();
    assert_eq!(shown(&world), Some(view(Corner::BottomRight, SelfViewSize::Small)));
    show(&world, json!({"visible":false})).await;
    // A surface without one shows nothing.
    world.render(card("plain", "side", false)).await;
    assert_eq!(shown(&world), None);
}

#[tokio::test]
async fn show_self_view_tool_sets_and_clears() {
    let world = world(300).await;
    // Without a camera nothing shows.
    let (content, failed) = show(&world, json!({"visible":true})).await;
    assert_eq!((content["error"].clone(), failed), (json!("no_camera"), true));
    let _shutter = camera(&world, Shutter::Open);
    let (content, failed) = show(&world, json!({"visible":true})).await;
    assert_eq!(
        (content, failed),
        (
            json!({"self_view":{"visible":true,"corner":"bottom_right","size":"small"}}),
            false
        )
    );
    show(&world, json!({"visible":true,"corner":"top_right","size":"medium"})).await;
    assert_eq!(shown(&world), Some(view(Corner::TopRight, SelfViewSize::Medium)));
    let (content, failed) = show(&world, json!({"visible":false})).await;
    assert_eq!((content, failed), (json!({"self_view":null}), false));
    assert_eq!(shown(&world), None);
    let (content, failed) = show(&world, json!({"visible":true,"corner":"middle"})).await;
    assert_eq!((content["error"].clone(), failed), (json!("arguments"), true));
    assert_eq!(
        reasons(&world),
        [
            (json!(true), json!("tool")),
            (json!(true), json!("tool")),
            (json!(false), json!("tool"))
        ]
    );
}

#[tokio::test]
async fn self_view_cleared_on_shutter() {
    let world = world(300).await;
    let shutter = camera(&world, Shutter::Closed);
    let (content, failed) = show(&world, json!({"visible":true})).await;
    assert_eq!((content["error"].clone(), failed), (json!("shuttered"), true));
    world.render(card("selfie", "side", true)).await;
    assert_eq!(shown(&world), None, "a closed shutter shows no CameraView either");
    shutter.send_replace(Shutter::Open);
    show(&world, json!({"visible":true})).await;
    assert!(shown(&world).is_some());
    let mut views = world.a2ui.self_view();
    shutter.send_replace(Shutter::Closed);
    views.wait_for(Option::is_none).await.unwrap();
    // Opening it again brings nothing back by itself.
    shutter.send_replace(Shutter::Open);
    assert_eq!(shown(&world), None);
    assert_eq!(
        reasons(&world),
        [(json!(true), json!("tool")), (json!(false), json!("shutter"))]
    );
}

#[tokio::test]
async fn full_screen_card_clears_self_view() {
    let world = world(300).await;
    let _shutter = camera(&world, Shutter::Open);
    show(&world, json!({"visible":true})).await;
    // A side card leaves the corner tile up; a full-screen card replaces it.
    world.render(card("side", "side", false)).await;
    assert_eq!(shown(&world), Some(view(Corner::BottomRight, SelfViewSize::Small)));
    world.render(card("full", "full", false)).await;
    assert_eq!(shown(&world), None);
    // A full-screen card that holds a CameraView shows it.
    world.render(card("selfie", "full", true)).await;
    assert_eq!(shown(&world), Some(view(Corner::TopLeft, SelfViewSize::Medium)));
    assert_eq!(
        reasons(&world),
        [
            (json!(true), json!("tool")),
            (json!(false), json!("full_card")),
            (json!(true), json!("surface"))
        ]
    );
}

#[tokio::test]
async fn self_view_mute_clears_and_refuses_until_unmuted() {
    let world = world(300).await;
    let _shutter = camera(&world, Shutter::Open);
    world.render(card("selfie", "side", true)).await;
    world.a2ui.self_view_muted(true);
    assert_eq!(shown(&world), None);
    let (content, failed) = show(&world, json!({"visible":true})).await;
    assert_eq!((content["error"].clone(), failed), (json!("muted"), true));
    world.a2ui.self_view_muted(false);
    assert_eq!(shown(&world), None, "nothing comes back by itself");
    assert!(!show(&world, json!({"visible":true})).await.1);
    assert_eq!(
        reasons(&world),
        [
            (json!(true), json!("surface")),
            (json!(false), json!("mute")),
            (json!(true), json!("tool"))
        ]
    );
}
