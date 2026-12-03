use super::*;
use serde_json::json;

const PICTURE: &str = "https://images.e2e.test/a.png"; // lint-rules: allow-literal synthetic image URL, never fetched

fn model(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap()
}

#[test]
fn a_pointer_sets_nested_values_null_deletes_and_the_root_is_replaced() {
    let mut data = model(&json!({"a":{"b":1},"keep":true}));
    set(&mut data, Some("/a/c"), json!(2));
    set(&mut data, Some("/new/deep"), json!("x"));
    set(&mut data, Some("/a~1b"), json!(3));
    set(&mut data, Some("/keep"), Value::Null);
    assert_eq!(
        Value::Object(data.clone()),
        json!({"a":{"b":1,"c":2},"new":{"deep":"x"},"a/b":3})
    );
    set(&mut data, None, json!({"only":1}));
    assert_eq!(Value::Object(data.clone()), json!({"only":1}));
    set(&mut data, Some("/"), json!("not an object"));
    assert_eq!(
        Value::Object(data),
        json!({"only":1}),
        "a scalar never replaces the model"
    );
}

fn surface(messages: &Value) -> Store {
    let mut store = Store::default();
    for message in messages.as_array().unwrap() {
        let message: ServerMessage = serde_json::from_value(message.clone()).unwrap();
        assert!(store.apply(&message));
    }
    store
}

#[test]
fn updates_replace_components_by_id_and_the_replay_is_one_create() {
    let store = surface(&json!([
        {"version":"1.0","createSurface":{"surfaceId":"s","components":[
            {"id":"root","component":"Column","children":["t"]},{"id":"t","component":"Text","text":"a"}]}},
        {"version":"1.0","updateComponents":{"surfaceId":"s","components":[
            {"id":"t","component":"Divider"},{"id":"u","component":"Text","text":"b"}]}},
        {"version":"1.0","updateDataModel":{"surfaceId":"s","path":"/n","value":4}}
    ]));
    let open = store.open().unwrap();
    assert_eq!(
        open.counts(),
        BTreeMap::from([("Column", 1), ("Divider", 1), ("Text", 1)])
    );
    assert_eq!(open.component("t"), Some("Divider"));
    let replay = serde_json::to_value(store.replay()).unwrap();
    assert_eq!(replay[0]["createSurface"]["dataModel"], json!({"n":4}));
    assert_eq!(replay[0]["createSurface"]["components"][1]["component"], "Divider");
    assert_eq!(replay.as_array().unwrap().len(), 1);
}

#[test]
fn a_message_for_another_surface_changes_nothing_and_delete_clears() {
    let mut store = surface(&json!([{"version":"1.0","createSurface":{"surfaceId":"s"}}]));
    let other: ServerMessage =
        serde_json::from_value(json!({"version":"1.0","updateDataModel":{"surfaceId":"t","value":{"x":1}}})).unwrap();
    assert!(!store.apply(&other));
    let delete: ServerMessage =
        serde_json::from_value(json!({"version":"1.0","deleteSurface":{"surfaceId":"s"}})).unwrap();
    assert!(store.apply(&delete));
    assert_eq!(store.replay(), Vec::<ServerMessage>::new());
}

#[test]
fn a_literal_gallery_index_moves_in_the_component() {
    let mut store = surface(&json!([{"version":"1.0","createSurface":{"surfaceId":"g","components":[
        {"id":"root","component":"Gallery","@catalogId":"urn:portos:echo:a2ui:catalog:v1",
         "images":[{"url":PICTURE},{"url":PICTURE}]}]}}]));
    let open = store.open_mut().unwrap();
    assert!(open.move_gallery(1));
    assert_eq!(open.images(), Some(2));
    let replay = serde_json::to_value(store.replay()).unwrap();
    assert_eq!(replay[0]["createSurface"]["components"][0]["index"], json!(1.0));
}

#[test]
fn three_draws_within_thirty_seconds_are_a_crash_loop() {
    let mut store = surface(&json!([{"version":"1.0","createSurface":{"surfaceId":"s"}}]));
    let open = store.open_mut().unwrap();
    let start = Instant::now();
    assert!(!open.rendered(start));
    assert!(!open.rendered(start + Duration::from_secs(20)));
    assert!(
        !open.rendered(start + Duration::from_secs(45)),
        "the first draw left the window"
    );
    assert!(open.rendered(start + Duration::from_secs(46)));
}
