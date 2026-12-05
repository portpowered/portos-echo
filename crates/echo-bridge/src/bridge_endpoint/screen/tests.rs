//! T3: the screen's Port OS commands run the voice agent's own paths. A
//! `show-surface` leaves the rows and page replay `screen_render` leaves; a
//! bad one is refused with nothing shown; `close-surface` deletes the surface;
//! `get-surface` reads it back; `show-expression` shows a face as
//! `show_emotion` does; a headless bridge refuses and declares nothing.
use super::*;
use crate::{
    bridge_endpoint::{
        commands::{self, Prepared},
        snapshot::Camera,
    },
    bridge_mcp::bridge_presentation::Presentation,
    bridge_trace::Trace,
    bridge_voice::Art,
};
use echo_contracts::{endpoint::CAPABILITY_PREFIX, secret::Secret};
use echo_screen_contract::UiState;
use portos_device::Command;
use std::time::Duration;
use tokio::{
    sync::{mpsc, watch},
    time::Instant,
};

const BASIC: &str = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json"; // lint-rules: allow-literal A2UI basic catalog identifier, never fetched

struct World {
    screen: ScreenCommands,
    a2ui: A2ui,
    log: Trace,
    trace: std::path::PathBuf,
    _server: echo_screen_server::ScreenServer,
    _states: mpsc::Sender<UiState>,
    _faces: mpsc::Receiver<UiState>,
    _root: tempfile::TempDir,
}

async fn world() -> World {
    // The state sender stays open: a server whose states end drains its streams.
    let (states, receiver) = mpsc::channel(1);
    let server = echo_screen_server::serve(
        ([127, 0, 0, 1], 0).into(),
        Secret::new("synthetic-endpoint-pair".into()),
        receiver,
    )
    .await
    .unwrap();
    let a2ui = A2ui::new(server.a2ui(), 300);
    let root = tempfile::tempdir().unwrap();
    let trace = root.path().join("trace");
    let log = Trace::open(&trace, "api_key").unwrap();
    a2ui.attach_trace(log.clone());
    let (send, faces) = mpsc::channel(8);
    let drawn = Faces::new(Presentation::new(Some(send)), log.clone(), Art::Drawn(&["happy"]));
    World {
        screen: ScreenCommands::new(Some(a2ui.clone()), Some(drawn)),
        a2ui,
        log,
        trace,
        _server: server,
        _states: states,
        _faces: faces,
        _root: root,
    }
}

impl World {
    /// The rows of `event`, without their timing.
    fn rows(&self, event: &str) -> Vec<Value> {
        std::fs::read_to_string(&self.trace)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|row| row["event"] == event)
            .map(|mut row| {
                row.as_object_mut().unwrap().remove("elapsed_ms");
                row
            })
            .collect()
    }

    /// Send one command as the gateway delivers it; the report it prepares.
    async fn send(&self, interface: &str, name: &str, body: Value) -> Value {
        reply(&self.screen, Some(&self.log), interface, name, body).await
    }
}

async fn reply(screen: &ScreenCommands, trace: Option<&Trace>, interface: &str, name: &str, body: Value) -> Value {
    let header = serde_json::from_value(json!({
        "namespace": format!("{CAPABILITY_PREFIX}{interface}"), "name": name, "version": "1.0", "id": "request-1",
    }))
    .unwrap();
    let (_serving, lease) = watch::channel(());
    let received = Instant::now();
    let command = Command {
        header,
        body,
        route: "synthetic-device".into(),
        received,
        deadline: received + Duration::from_secs(60),
        lease,
    };
    let prepared = commands::reply(command, &Camera::default(), screen, trace, |report| {
        serde_json::to_value(report).unwrap()
    })
    .await;
    // A screen command is answered by one plain report; anything else fails the caller's assertions.
    match prepared {
        Prepared::Reply(report) => report,
        Prepared::Snapshot { .. } | Prepared::Speaker { .. } => Value::Null,
    }
}

fn card(surface: &str) -> Value {
    json!([
        {"version":"1.0","createSurface":{"surfaceId":surface,"catalogId":BASIC,"dataModel":{"title":"Dinner"}}},
        {"version":"1.0","updateComponents":{"surfaceId":surface,"components":[
            {"id":"root","component":"Column","children":["title"]},
            {"id":"title","component":"Text","text":"# Dinner at 7"}
        ]}}
    ])
}

fn ack() -> Value {
    json!({"requestId":"request-1","ack":{}})
}

fn refused(code: &str) -> Value {
    json!({"requestId":"request-1","error":{"code":code}})
}

#[tokio::test]
async fn show_surface_renders_as_screen_render_does() {
    let voice = world().await;
    let endpoint = world().await;
    let tool = voice
        .a2ui
        .call_tool(bridge_a2ui::RENDER, &json!({ "messages": card("dinner") }))
        .await
        .unwrap();
    assert!(!tool.is_error);
    let body = json!({"surfaceId":"dinner","a2ui":card("dinner")});
    assert_eq!(endpoint.send(GENERATIVE_UI, "show-surface", body).await, ack());
    for event in ["a2ui.tool", "a2ui.surface", "a2ui.sent"] {
        assert_eq!(endpoint.rows(event), voice.rows(event), "{event}");
    }
    assert_eq!(endpoint.a2ui.replay().await, voice.a2ui.replay().await);
    assert_eq!(
        endpoint.a2ui.replay().await.len(),
        1,
        "the page replays the one surface"
    );
    let audit = &endpoint.rows("endpoint.command")[0];
    assert_eq!((&audit["name"], &audit["code"]), (&json!("show-surface"), &json!("OK")));
}

#[tokio::test]
async fn bad_surfaces_are_refused_and_nothing_is_shown() {
    let world = world().await;
    let mut late = card("dinner");
    late.as_array_mut().unwrap().reverse();
    let mut other = card("dinner");
    other[1]["updateComponents"]["surfaceId"] = json!("lunch");
    let mut blink = card("dinner");
    blink[1]["updateComponents"]["components"][1]["component"] = json!("Blink");
    let huge = json!([{"version":"1.0","createSurface":{"surfaceId":"dinner","catalogId":BASIC,
        "dataModel":{"title":"x".repeat(MAX_PAYLOAD_BYTES)}}}]);
    for (name, body) in [
        ("show-surface", json!({"surfaceId":"dinner","a2ui":late})),
        ("show-surface", json!({"surfaceId":"dinner","a2ui":other})),
        ("show-surface", json!({"surfaceId":"dinner","a2ui":blink})),
        ("show-surface", json!({"surfaceId":"dinner","a2ui":huge})),
        ("show-surface", json!({"surfaceId":"-dinner","a2ui":card("-dinner")})),
        (
            "show-surface",
            json!({"surfaceId":"dinner","a2ui":card("dinner"),"extra":true}),
        ),
        ("update-surface", json!({"surfaceId":"dinner","a2ui":card("dinner")})),
    ] {
        assert_eq!(
            world.send(GENERATIVE_UI, name, body.clone()).await,
            refused("INVALID_REQUEST"),
            "{body}"
        );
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
    assert_eq!(
        tools,
        [json!("decode"), json!("unknown_surface")],
        "only the renderer's own refusals"
    );
    assert_eq!(world.a2ui.replay().await, Vec::<Value>::new());
    assert_eq!(world.rows("a2ui.sent"), Vec::<Value>::new());
}

#[tokio::test]
async fn a_surface_is_updated_read_back_and_closed() {
    let world = world().await;
    let show = json!({"surfaceId":"dinner","a2ui":card("dinner")});
    assert_eq!(world.send(GENERATIVE_UI, "show-surface", show).await, ack());
    let update = json!({"surfaceId":"dinner","a2ui":[
        {"version":"1.0","updateDataModel":{"surfaceId":"dinner","path":"/title","value":"Lunch"}}]});
    assert_eq!(world.send(GENERATIVE_UI, "update-surface", update).await, ack());
    let read = world.send(GENERATIVE_UI, "get-surface", json!({})).await;
    let surface = &read["getSurfaceResponse"];
    assert_eq!(
        (&surface["surfaceId"], &surface["visible"], &surface["sequence"]),
        (&json!("dinner"), &json!(true), &json!(2))
    );
    assert_eq!(
        surface["components"][1],
        json!({"id":"title","component":"Text","text":"# Dinner at 7"})
    );
    assert_eq!(surface["dataModel"], json!({"title":"Lunch"}));
    assert_eq!(surface["display"]["viewingDistance"], "ARM_LENGTH");
    assert_eq!(
        world
            .send(GENERATIVE_UI, "get-surface", json!({"surfaceId":"lunch"}))
            .await,
        refused("NOT_FOUND")
    );

    let close = json!({"surfaceId":"dinner"});
    assert_eq!(world.send(GENERATIVE_UI, "close-surface", close.clone()).await, ack());
    let deleted = world.rows("a2ui.surface").pop().unwrap();
    assert_eq!(
        (&deleted["op"], &deleted["reason"]),
        (&json!("deleted"), &json!("tool"))
    );
    assert_eq!(world.a2ui.replay().await, Vec::<Value>::new());
    let read = world.send(GENERATIVE_UI, "get-surface", json!({})).await;
    assert_eq!(
        (
            &read["getSurfaceResponse"]["surfaceId"],
            &read["getSurfaceResponse"]["sequence"]
        ),
        (&Value::Null, &json!(0))
    );
    assert_eq!(read["getSurfaceResponse"]["components"], json!([]));
    assert_eq!(
        world.send(GENERATIVE_UI, "close-surface", close).await,
        refused("NOT_FOUND")
    );
    assert_eq!(
        world.send(GENERATIVE_UI, "close-surface", json!({})).await,
        refused("INVALID_REQUEST")
    );
}

#[tokio::test]
async fn show_expression_makes_the_face_show_emotion_makes() {
    let world = world().await;
    let happy = json!({"expression":"HAPPY","durationMs":9000});
    assert_eq!(world.send(EXPRESSION, "show-expression", happy).await, ack());
    let shown = world.rows("emotion.shown");
    assert_eq!(
        (&shown[0]["name"], &shown[0]["duration_ms"], &shown[0]["requested_ms"]),
        (&json!("happy"), &json!(8000), &json!(9000))
    );
    let sleepy = json!({"expression":"SLEEPY"});
    assert_eq!(
        world.send(EXPRESSION, "show-expression", sleepy).await,
        refused("NOT_SUPPORTED")
    );
    assert_eq!(world.rows("emotion.skipped")[0]["reason"], "no_art");
    assert_eq!(
        world
            .send(EXPRESSION, "show-expression", json!({"expression":"happy"}))
            .await,
        refused("INVALID_REQUEST")
    );
}

#[tokio::test]
async fn a_headless_bridge_refuses_and_declares_nothing() {
    let headless = ScreenCommands::default();
    assert!(headless.registration().is_none());
    let show = json!({"surfaceId":"dinner","a2ui":card("dinner")});
    for (interface, name, body) in [
        (GENERATIVE_UI, "show-surface", show),
        (GENERATIVE_UI, "get-surface", json!({})),
        (EXPRESSION, "show-expression", json!({"expression":"HAPPY"})),
    ] {
        assert_eq!(
            reply(&headless, None, interface, name, body).await,
            refused("NOT_READY")
        );
    }
    let other = reply(&headless, None, GENERATIVE_UI, "get-components", json!({})).await;
    assert_eq!(other, refused("UNSUPPORTED_COMMAND"));
}

#[tokio::test]
async fn the_registration_declares_both_interfaces_from_the_catalogs() {
    let world = world().await;
    let report = serde_json::to_value(world.screen.registration().unwrap()).unwrap();
    let ui = &report["generativeUi"];
    assert_eq!(ui["catalogVersion"], "1.0");
    assert_eq!(ui["catalogIds"], json!([BASIC, "urn:portos:echo:a2ui:catalog:v1"]));
    assert_eq!(ui["maxPayloadBytes"], 49_152);
    assert_eq!(
        ui["display"],
        json!({"widthPx":1280,"heightPx":800,"widthDp":960,"heightDp":600,"density":4.0 / 3.0,
            "safeAreaInsetDp":0,"viewingDistance":"ARM_LENGTH"})
    );
    let names: Vec<_> = ui["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].clone())
        .collect();
    let expected: Vec<_> = NAMES
        .iter()
        .map(|(name, _)| json!(name))
        .filter(|name| *name != "Map")
        .collect();
    assert_eq!(names, expected, "Map only with a Maps key");
    let text = &ui["components"][0];
    assert_eq!(text["properties"]["properties"]["component"], json!({"const":"Text"}));
    assert!(
        text["rendering"]
            .as_str()
            .is_some_and(|rendering| !rendering.is_empty())
    );
    let faces: Vec<_> = report["expression"]["supportedExpressions"].as_array().unwrap().clone();
    assert_eq!(faces.len(), 10);
    assert_eq!((&faces[0], &faces[9]), (&json!("HAPPY"), &json!("THINKING")));
    assert_eq!(
        report.as_object().unwrap().len(),
        2,
        "nothing else rides on the registration"
    );
}
