use super::*;

fn invalid_because(field: &str, reason: &str) -> Value {
    let mut answer = json!({"requestId":"request-1","error":{"code":"INVALID_REQUEST","reason":reason}});
    if !field.is_empty() {
        answer["error"]["field"] = json!(field);
    }
    answer
}

/// A bad `show-surface` body, where its refusal points and a part of the reason.
type Bad = (Value, &'static str, &'static str);

fn show(a2ui: &Value) -> Value {
    json!({"surfaceId":"dinner","a2ui":a2ui})
}

/// Bodies refused for their shape, before the renderer sees them.
fn misshapen() -> Vec<Bad> {
    let mut late = card("dinner");
    late.as_array_mut().unwrap().reverse();
    let mut other = card("dinner");
    other[1]["updateComponents"]["surfaceId"] = json!("lunch");
    let mut two = card("dinner");
    let update = two[1]["updateComponents"].take();
    two[0]["updateComponents"] = update;
    let huge = json!([{"version":"1.0","createSurface":{"surfaceId":"dinner","catalogId":BASIC,
        "dataModel":{"title":"x".repeat(MAX_PAYLOAD_BYTES)}}}]);
    let mut extra = show(&card("dinner"));
    extra["extra"] = json!(true);
    let id = json!({"surfaceId":"-dinner","a2ui":card("-dinner")});
    vec![
        (show(&late), "/a2ui/0/updateComponents", "a show starts with"),
        (
            show(&other),
            "/a2ui/1/updateComponents/surfaceId",
            "not the command's `surfaceId`",
        ),
        (show(&two), "/a2ui/0", "exactly one of `createSurface`"),
        (show(&huge), "/a2ui", "`maxPayloadBytes`"),
        (id, "/surfaceId", "not a valid surface id"),
        (extra, "/extra", ""),
        (json!({"a2ui":card("dinner")}), "/surfaceId", ""),
    ]
}

/// Bodies whose refused text the renderer quotes; it knows no place for them.
fn quoted() -> Vec<Bad> {
    let mut call = card("dinner");
    call[1]["updateComponents"]["components"][1]["text"] = json!({"@call":"formatString('Dinner with Ana')"});
    let mut data = card("dinner");
    data[0]["createSurface"]["dataModel"] = json!({"note":{"@call":"Dinner with Ana"}});
    let mut catalog = card("dinner");
    catalog[0]["createSurface"]["catalogId"] = json!("Dinner");
    vec![
        (show(&call), "", "function: the function is in neither catalog"),
        (show(&data), "", "function: the function is in neither catalog"),
        (show(&catalog), "", "unknown_catalog: the page registers only"),
    ]
}

/// Bodies the renderer refuses.
fn undrawable() -> Vec<Bad> {
    let mut blink = card("dinner");
    blink[1]["updateComponents"]["components"][1]["component"] = json!("Blink");
    let mut wrong = card("dinner");
    wrong[1]["updateComponents"]["components"][1]["variant"] = json!("Dinner");
    let mut icon = card("dinner");
    icon[1]["updateComponents"]["components"][1] = json!({"id":"title","component":"Icon","name":"notAnIcon"});
    vec![
        (
            show(&blink),
            "/a2ui/1",
            "component `title`: `Blink` is in neither catalog",
        ),
        (show(&wrong), "/a2ui/1", "component `title` (Text): "),
        (show(&icon), "/a2ui/1/updateComponents/components/1", "title"),
    ]
}

#[tokio::test]
async fn bad_surfaces_are_refused_with_a_pointer_a_reason_and_nothing_is_shown() {
    let world = world().await;
    let shows = misshapen()
        .into_iter()
        .chain(undrawable())
        .chain(quoted())
        .map(|bad| ("show-surface", bad));
    let late = (show(&card("dinner")), "/a2ui/0/createSurface", "an update takes");
    for (name, (body, field, reason)) in shows.chain([("update-surface", late)]) {
        let answer = world.send(GENERATIVE_UI, name, body.clone()).await;
        let said = answer["error"]["reason"].as_str().unwrap_or_default();
        assert!(
            said.contains(reason) && said.is_empty() == reason.is_empty(),
            "{answer}"
        );
        assert!(!said.contains("Dinner"), "no content: {answer}");
        let expected = if said.is_empty() {
            invalid(field)
        } else {
            invalid_because(field, said)
        };
        assert_eq!(answer, expected, "{body}");
    }
    let update = json!({"surfaceId":"dinner","a2ui":[
        {"version":"1.0","updateDataModel":{"surfaceId":"dinner","path":"/title","value":"Lunch"}}]});
    assert_eq!(
        world.send(GENERATIVE_UI, "update-surface", update).await,
        refused("NOT_FOUND")
    );
    let tools: Vec<_> = world
        .rows("a2ui.tool")
        .iter()
        .map(|row| row["error"]["code"].clone())
        .collect();
    assert_eq!(tools.len(), 7, "only the renderer's own refusals: {tools:?}");
    assert_eq!((&tools[0], &tools[6]), (&json!("decode"), &json!("unknown_surface")));
    assert_eq!(world.a2ui.replay().await, Vec::<Value>::new());
    assert_eq!(world.rows("a2ui.sent"), Vec::<Value>::new());
}
