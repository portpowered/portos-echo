//! Where a surface sits (owner 2026-12-05): a createSurface asks with
//! `metadata.extensions.echo_placement`, the bridge refuses any other value
//! before anything is sent, and traces what was asked and where the page put it.
use super::*;

fn card(placement: Option<&str>) -> Value {
    let mut create = json!({"surfaceId":"card","catalogId":BASIC,"components":[
        {"id":"root","component":"Text","text":"Hello"}]});
    if let Some(placement) = placement {
        create["metadata"] = json!({"extensions":{"echo_placement":placement,"other_key":1}});
    }
    json!([{ "version": "1.0", "createSurface": create }])
}

#[tokio::test]
async fn an_unknown_placement_is_refused_and_nothing_is_sent() {
    let world = world(300).await;
    let (content, failed) = world.render(card(Some("sideways"))).await;
    assert!(failed);
    assert_eq!(
        (content["error"].clone(), content["at"].clone()),
        (json!("value"), json!("echo_placement"))
    );
    assert_eq!(world.rows("a2ui.sent"), Vec::<Value>::new());
}

#[tokio::test]
async fn the_created_row_names_the_placement_asked_and_the_page_report_where_it_went() {
    let world = world(300).await;
    world.render(card(None)).await;
    world.render(card(Some("side"))).await;
    let asked: Vec<_> = world
        .rows("a2ui.surface")
        .iter()
        .filter(|row| row["op"] == "created")
        .map(|row| row["placement"].clone())
        .collect();
    assert_eq!(asked, [json!("auto"), json!("side")]);
    world
        .a2ui
        .received(action("echo.placed", "card", &json!({"placement":"overflow"})))
        .await;
    let page = world.rows("a2ui.page");
    let placed = page.last().unwrap();
    assert_eq!(
        [&placed["report"], &placed["surface_id"], &placed["placement"]],
        [&json!("placed"), &json!("card"), &json!("overflow")]
    );
    // No slot carries why and what the page measured, sizes in CSS px.
    let missed = json!({"placement":"no_slot","slot_miss":"narrow","area_w":960,"area_h":600,
        "left":672,"surface_w":936,"surface_h":400});
    world.a2ui.received(action("echo.placed", "card", &missed)).await;
    let mut row = world.rows("a2ui.page").last().unwrap().clone();
    let mut expected = missed;
    expected["report"] = json!("placed");
    expected["surface_id"] = json!("card");
    row.as_object_mut()
        .unwrap()
        .retain(|key, _| expected.get(key).is_some());
    assert_eq!(row, expected);
}

/// `echo.rendered` traces what the surface is made of, structure only: a type
/// name or tree that could carry a value is dropped.
#[tokio::test]
async fn the_rendered_row_traces_the_shape_and_no_values() {
    let world = world(300).await;
    world.render(card(Some("side"))).await;
    let shape = json!({"types":{"Text":1,"Noodle bar":1},"tree":"Text","images":0,"picture_rows":0});
    world.a2ui.received(action("echo.rendered", "card", &shape)).await;
    let row = world.rows("a2ui.page").last().unwrap().clone();
    assert_eq!(
        [&row["report"], &row["types"], &row["tree"], &row["picture_rows"]],
        [&json!("rendered"), &json!({"Text":1}), &json!("Text"), &json!(0)]
    );
    let valued = json!({"tree":"Text(Noodle bar: 5 min walk)"});
    world.a2ui.received(action("echo.rendered", "card", &valued)).await;
    assert_eq!(world.rows("a2ui.page").last().unwrap().get("tree"), None);
}
