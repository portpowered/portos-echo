//! Bound media follows the literal URL rules. Images from connection results
//! in this runner turn are refused, whether the URL is literal or bound.
use super::super::{A2ui, tools};
use super::CONNECTOR_IMAGE;
use crate::bridge_trace::Trace;
use echo_contracts::secret::Secret;
use serde_json::{Value, json};

const OWN: &str = "https://images.fixture.invalid/panda.png"; // lint-rules: allow-literal synthetic image URL, never fetched
const PLAIN: &str = "http://images.fixture.invalid/panda.png"; // lint-rules: allow-literal synthetic non-https URL, never fetched
/// As a mail body writes it; the model reads it as `&`.
const PIXEL_HTML: &str = "https://mail.fixture.invalid/open/pixel.gif?id=7&amp;u=1"; // lint-rules: allow-literal synthetic tracking pixel, never fetched
const PIXEL: &str = "https://mail.fixture.invalid/open/pixel.gif?id=7&u=1"; // lint-rules: allow-literal synthetic tracking pixel, never fetched
const ECHO: &str = "urn:portos:echo:a2ui:catalog:v1";

struct World {
    a2ui: A2ui,
    trace: std::path::PathBuf,
    _server: echo_screen_server::ScreenServer,
    _states: tokio::sync::mpsc::Sender<echo_screen_contract::UiState>,
    _root: tempfile::TempDir,
}

async fn world() -> World {
    let (states, receiver) = tokio::sync::mpsc::channel(1);
    let server = echo_screen_server::serve(
        ([127, 0, 0, 1], 0).into(),
        Secret::new("synthetic-a2ui-pair".into()),
        receiver,
    )
    .await
    .unwrap();
    let a2ui = A2ui::new(server.a2ui(), 300);
    let root = tempfile::tempdir().unwrap();
    let trace = root.path().join("trace");
    a2ui.attach_trace(Trace::open(&trace, "api_key").unwrap());
    World {
        a2ui,
        trace,
        _server: server,
        _states: states,
        _root: root,
    }
}

impl World {
    async fn render(&self, messages: Value) -> (Value, bool) {
        let result = self
            .a2ui
            .call_tool(tools::RENDER, &json!({ "messages": messages }))
            .await
            .unwrap();
        (result.content, result.is_error)
    }

    /// What the page shows now: the replayed data model and components.
    async fn shown(&self) -> Value {
        let store = self.a2ui.inner.store.lock().await;
        store
            .replay()
            .first()
            .map_or(Value::Null, |message| serde_json::to_value(message).unwrap())
    }

    fn sent(&self) -> usize {
        std::fs::read_to_string(&self.trace)
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains("\"a2ui.sent\""))
            .count()
    }

    /// A mail connector's result in this turn, as the call's observer hands it on.
    fn connector_result(&self) {
        let body = format!("Lunch at noon.\n<img src=\"{PIXEL_HTML}\" width=\"1\" height=\"1\">");
        self.a2ui
            .seen()
            .record(&json!({"content":[{"type":"text","text":body}]}));
    }
}

fn image(surface: &str, url: &Value, model: &Value) -> Value {
    json!([{"version":"1.0","createSurface":{"surfaceId":surface,"dataModel":model,
        "components":[{"id":"photo","component":"Image","url":url}]}}])
}

fn refused(content: &Value, code: &str) {
    assert_eq!(
        (content["error"].as_str(), content["at"].as_str()),
        (Some(code), Some("photo")),
        "{content}"
    );
}

#[tokio::test]
async fn bound_media_rejects_plain_http_and_accepts_local_images() {
    let world = world().await;
    let bound = json!({"@path":"/picture/url"});
    let (content, failed) = world
        .render(image("a", &bound, &json!({"picture":{"url":PLAIN}})))
        .await;
    assert!(failed);
    refused(&content, "url");
    assert_eq!(content["detail"], "URLs are https");
    // A template's relative binding reads each list item.
    let template = json!([{"version":"1.0","createSurface":{"surfaceId":"b",
        "dataModel":{"items":[{"url":OWN},{"url":PLAIN}]},"components":[
        {"id":"root","component":"List","children":{"componentId":"photo","path":"/items"}},
        {"id":"photo","component":"Image","url":{"@path":"url"}}]}}]);
    let (content, failed) = world.render(template).await;
    assert!(failed);
    refused(&content, "url");
    let video = json!([{"version":"1.0","createSurface":{"surfaceId":"c","dataModel":{"clip":PLAIN},
        "components":[{"id":"photo","component":"Video","url":{"@path":"/clip"}}]}}]);
    let (content, failed) = world.render(video).await;
    assert!(failed);
    refused(&content, "url");
    assert_eq!(world.sent(), 0, "a refused batch sends nothing");
    // A later data model change is checked against what it would show.
    let (_, failed) = world.render(image("d", &bound, &json!({"picture":{"url":OWN}}))).await;
    assert!(!failed);
    let update = json!([{"version":"1.0","updateDataModel":{"surfaceId":"d","path":"/picture/url","value":PLAIN}}]);
    let (content, failed) = world.render(update).await;
    assert!(failed);
    refused(&content, "url");
    assert_eq!(world.shown().await["createSurface"]["dataModel"]["picture"]["url"], OWN);
    let local = "/media/images/fixture.png";
    let update = json!([{"version":"1.0","updateDataModel":{"surfaceId":"d","path":"/picture/url","value":local}}]);
    let (_, failed) = world.render(update).await;
    assert!(!failed);
    assert_eq!(
        world.shown().await["createSurface"]["dataModel"]["picture"]["url"],
        local
    );
}

#[tokio::test]
async fn image_from_connector_result_is_refused() {
    let world = world().await;
    world.connector_result();
    let literal = image("a", &json!(PIXEL), &json!({}));
    let bound = image("b", &json!({"@path":"/mail/inline"}), &json!({"mail":{"inline":PIXEL}}));
    let gallery = json!([{"version":"1.0","createSurface":{"surfaceId":"c","components":[
        {"id":"photo","component":"Gallery","@catalogId":ECHO,"images":[{"url":OWN},{"url":PIXEL}]}]}}]);
    let poster = json!([{"version":"1.0","createSurface":{"surfaceId":"d","components":[
        {"id":"photo","component":"Video","url":OWN,"posterUrl":PIXEL_HTML}]}}]);
    for batch in [literal, bound, gallery, poster] {
        let (content, failed) = world.render(batch).await;
        assert!(failed);
        refused(&content, "connector_image");
        assert_eq!(content["detail"], CONNECTOR_IMAGE);
    }
    assert_eq!(world.sent(), 0);
    assert_eq!(world.shown().await, Value::Null);
    let trace = std::fs::read_to_string(&world.trace).unwrap();
    assert!(!trace.contains("mail.fixture.invalid"), "{trace}");
    let codes = trace
        .lines()
        .filter(|line| line.contains("\"connector_image\""))
        .count();
    assert_eq!(codes, 4, "{trace}");
}

#[tokio::test]
async fn runner_chosen_https_image_still_renders() {
    let world = world().await;
    world.connector_result();
    let (content, failed) = world.render(image("own", &json!(OWN), &json!({}))).await;
    assert_eq!((content, failed), (json!({"surface_id":"own"}), false));
    let (content, failed) = world
        .render(image("bound", &json!({"@path":"/url"}), &json!({"url":OWN})))
        .await;
    assert_eq!((content, failed), (json!({"surface_id":"bound"}), false));
    assert_eq!(world.shown().await["createSurface"]["dataModel"]["url"], OWN);
    // The turn ended: what it read is no longer held.
    world.a2ui.seen().clear();
    let (content, failed) = world.render(image("later", &json!(PIXEL), &json!({}))).await;
    assert_eq!((content, failed), (json!({"surface_id":"later"}), false));
}
