//! T3: the screen's Port OS commands run the voice agent's own paths. A
//! `show-surface` leaves the rows and page replay `screen_render` leaves; a
//! bad one is refused with a pointer and nothing shown; every surface command
//! answers the surface; `close-surface` deletes it; `show-expression` shows a
//! face as `show_emotion` does, `NEUTRAL` ends it, and a face that times out
//! reports `NEUTRAL`; `get-components` answers the catalogs' descriptors; a
//! headless bridge refuses and declares nothing; the declaration stays inside
//! Port OS's bounds.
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
use echo_contracts::{
    endpoint::{CAPABILITY_PREFIX, capability, wire},
    secret::Secret,
};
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
    let internal = |report: Report| serde_json::to_value(report).unwrap();
    prepare(screen, trace, (interface, name), body, internal).await
}

/// The command's one answer as `encode` writes it.
async fn prepare(
    screen: &ScreenCommands,
    trace: Option<&Trace>,
    (interface, name): (&str, &str),
    body: Value,
    encode: impl Fn(Report) -> Value,
) -> Value {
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
    let prepared = commands::reply(command, &Camera::default(), screen, trace, encode).await;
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

/// The `surface` claim of a surface command's answer.
fn surface(report: &Value) -> &Value {
    &report["surface"]
}

fn refused(code: &str) -> Value {
    json!({"requestId":"request-1","error":{"code":code}})
}

fn invalid(field: &str) -> Value {
    json!({"requestId":"request-1","error":{"code":"INVALID_REQUEST","field":field}})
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
    let report = endpoint.send(GENERATIVE_UI, "show-surface", body).await;
    assert_eq!(report["requestId"], "request-1");
    assert_eq!(
        (
            &surface(&report)["surfaceId"],
            &surface(&report)["visible"],
            &surface(&report)["sequence"]
        ),
        (&json!("dinner"), &json!(true), &json!(1))
    );
    assert_eq!(report.as_object().unwrap().len(), 2, "requestId and one reply claim");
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
async fn bad_surfaces_are_refused_with_a_pointer_and_nothing_is_shown() {
    let world = world().await;
    let mut late = card("dinner");
    late.as_array_mut().unwrap().reverse();
    let mut other = card("dinner");
    other[1]["updateComponents"]["surfaceId"] = json!("lunch");
    let mut blink = card("dinner");
    blink[1]["updateComponents"]["components"][1]["component"] = json!("Blink");
    let mut icon = card("dinner");
    icon[1]["updateComponents"]["components"][1] = json!({"id":"title","component":"Icon","name":"notAnIcon"});
    let huge = json!([{"version":"1.0","createSurface":{"surfaceId":"dinner","catalogId":BASIC,
        "dataModel":{"title":"x".repeat(MAX_PAYLOAD_BYTES)}}}]);
    let show = |a2ui: Value| json!({"surfaceId":"dinner","a2ui":a2ui});
    let mut extra = show(card("dinner"));
    extra["extra"] = json!(true);
    for (name, body, field) in [
        ("show-surface", show(late), "/a2ui/0/updateComponents"),
        ("show-surface", show(other), "/a2ui/1/updateComponents/surfaceId"),
        ("show-surface", show(blink), "/a2ui/1"),
        ("show-surface", show(icon), "/a2ui/1/updateComponents/components/1"),
        ("show-surface", show(huge), "/a2ui"),
        (
            "show-surface",
            json!({"surfaceId":"-dinner","a2ui":card("-dinner")}),
            "/surfaceId",
        ),
        ("show-surface", extra, "/extra"),
        ("show-surface", json!({"a2ui":card("dinner")}), "/surfaceId"),
        ("update-surface", show(card("dinner")), "/a2ui/0/createSurface"),
    ] {
        let answer = world.send(GENERATIVE_UI, name, body.clone()).await;
        assert_eq!(answer, invalid(field), "{body}");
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
    assert_eq!(tools.len(), 3, "only the renderer's own refusals: {tools:?}");
    assert_eq!((&tools[0], &tools[2]), (&json!("decode"), &json!("unknown_surface")));
    assert_eq!(world.a2ui.replay().await, Vec::<Value>::new());
    assert_eq!(world.rows("a2ui.sent"), Vec::<Value>::new());
}

#[tokio::test]
async fn every_surface_command_answers_the_surface_and_close_deletes_it() {
    let world = world().await;
    let show = json!({"surfaceId":"dinner","a2ui":card("dinner")});
    world.send(GENERATIVE_UI, "show-surface", show).await;
    let update = json!({"surfaceId":"dinner","a2ui":[
        {"version":"1.0","updateDataModel":{"surfaceId":"dinner","path":"/title","value":"Lunch"}}]});
    let updated = world.send(GENERATIVE_UI, "update-surface", update).await;
    assert_eq!(surface(&updated)["sequence"], 2);
    assert_eq!(surface(&updated)["dataModel"], json!({"title":"Lunch"}));
    let read = world.send(GENERATIVE_UI, "get-surface", json!({})).await;
    assert_eq!(surface(&read), surface(&updated), "get-surface reads what update left");
    assert_eq!(
        surface(&read)["components"][1],
        json!({"id":"title","component":"Text","text":"# Dinner at 7"})
    );
    assert_eq!(surface(&read)["display"]["viewingDistance"], "ARM_LENGTH");
    assert_eq!(
        world
            .send(GENERATIVE_UI, "get-surface", json!({"surfaceId":"lunch"}))
            .await,
        refused("NOT_FOUND")
    );

    let close = json!({"surfaceId":"dinner"});
    let closed = world.send(GENERATIVE_UI, "close-surface", close.clone()).await;
    assert_eq!(
        (
            &surface(&closed)["surfaceId"],
            &surface(&closed)["visible"],
            &surface(&closed)["sequence"]
        ),
        (&json!("dinner"), &json!(false), &json!(3))
    );
    let deleted = world.rows("a2ui.surface").pop().unwrap();
    assert_eq!(
        (&deleted["op"], &deleted["reason"]),
        (&json!("deleted"), &json!("tool"))
    );
    assert_eq!(world.a2ui.replay().await, Vec::<Value>::new());
    let read = world.send(GENERATIVE_UI, "get-surface", json!({})).await;
    assert_eq!(
        (
            &surface(&read)["surfaceId"],
            &surface(&read)["visible"],
            &surface(&read)["sequence"]
        ),
        (&Value::Null, &json!(false), &json!(0))
    );
    assert_eq!(surface(&read)["components"], json!([]));
    assert_eq!(
        world.send(GENERATIVE_UI, "close-surface", close).await,
        refused("NOT_FOUND")
    );
    assert_eq!(
        world.send(GENERATIVE_UI, "close-surface", json!({})).await,
        invalid("/surfaceId")
    );
}

#[tokio::test]
async fn show_expression_makes_the_face_show_emotion_makes_and_neutral_ends_it() {
    let world = world().await;
    let happy = json!({"expression":"HAPPY","durationMs":9000});
    let report = world.send(FACIAL_EXPRESSION, "show-expression", happy).await;
    assert_eq!(report["expression"], json!({"value":"HAPPY"}));
    assert!(report["sampledAtMs"].is_i64(), "the answer is stamped");
    assert_eq!(
        report.as_object().unwrap().len(),
        3,
        "requestId, sampledAtMs and expression"
    );
    let shown = world.rows("emotion.shown");
    assert_eq!(
        (&shown[0]["name"], &shown[0]["duration_ms"], &shown[0]["requested_ms"]),
        (&json!("happy"), &json!(8000), &json!(9000))
    );
    let neutral = world
        .send(FACIAL_EXPRESSION, "show-expression", json!({"expression":"NEUTRAL"}))
        .await;
    assert_eq!(neutral["expression"], json!({"value":"NEUTRAL"}));
    assert_eq!(world.rows("emotion.cleared").len(), 1);
    let sleepy = json!({"expression":"SLEEPY"});
    assert_eq!(
        world.send(FACIAL_EXPRESSION, "show-expression", sleepy).await,
        refused("NOT_SUPPORTED")
    );
    assert_eq!(world.rows("emotion.skipped")[0]["reason"], "no_art");
    for (body, field) in [
        (json!({"expression":"happy"}), "/expression"),
        (json!({"expression":"HAPPY","durationMs":"long"}), "/durationMs"),
        (json!({"expression":"HAPPY","colour":"red"}), "/colour"),
    ] {
        assert_eq!(
            world.send(FACIAL_EXPRESSION, "show-expression", body).await,
            invalid(field)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_face_that_times_out_reports_neutral_and_one_ended_early_does_not() {
    use futures_util::StreamExt;
    let world = world().await;
    let mut timeouts = Box::pin(world.screen.timeouts());
    let short = json!({"expression":"HAPPY","durationMs":500});
    world.send(FACIAL_EXPRESSION, "show-expression", short).await;
    let started = Instant::now();
    let ended = timeouts.next().await.unwrap();
    assert_eq!(
        started.elapsed(),
        Duration::from_millis(500),
        "the face's own duration, on the fake clock"
    );
    let ended = serde_json::to_value(ended).unwrap();
    assert_eq!(
        ended,
        json!({"expression":{"value":"NEUTRAL"}}),
        "plain state: no requestId"
    );

    world
        .send(FACIAL_EXPRESSION, "show-expression", json!({"expression":"HAPPY"}))
        .await;
    world
        .send(FACIAL_EXPRESSION, "show-expression", json!({"expression":"NEUTRAL"}))
        .await;
    let none = tokio::time::timeout(Duration::from_secs(10), timeouts.next()).await;
    assert!(none.is_err(), "a face NEUTRAL ended reports no timeout");
}

#[tokio::test]
async fn a_headless_bridge_refuses_and_declares_nothing() {
    let headless = ScreenCommands::default();
    assert_eq!(headless.capabilities().await, Vec::new());
    let show = json!({"surfaceId":"dinner","a2ui":card("dinner")});
    for (interface, name, body) in [
        (GENERATIVE_UI, "show-surface", show),
        (GENERATIVE_UI, "get-surface", json!({})),
        (GENERATIVE_UI, "get-components", json!({})),
        (FACIAL_EXPRESSION, "show-expression", json!({"expression":"HAPPY"})),
    ] {
        assert_eq!(
            reply(&headless, None, interface, name, body).await,
            refused("NOT_READY")
        );
    }
    let other = reply(&headless, None, GENERATIVE_UI, "get-catalog", json!({})).await;
    assert_eq!(other, refused("UNSUPPORTED_COMMAND"));
    let happy = json!({"expression":"HAPPY"});
    let old = reply(&headless, None, "expression", "show-expression", happy).await;
    assert_eq!(
        old,
        refused("UNSUPPORTED_COMMAND"),
        "only the facial-expression namespace"
    );
}

/// `get-components` is answered by the Echo from its catalogs: every
/// descriptor in a `get-components-response` correlated by the command id.
#[tokio::test]
async fn get_components_answers_every_descriptor_from_the_catalogs() {
    let world = world().await;
    let encode = |report: Report| serde_json::to_value(wire::message("synthetic-device", &report)).unwrap();
    let command = (GENERATIVE_UI, "get-components");
    let message = prepare(&world.screen, Some(&world.log), command, json!({}), encode).await;
    assert_eq!(message["header"]["name"], "get-components-response");
    assert_eq!(message["context"], json!({"correlationToken":"request-1"}));
    let components = &message["payload"];
    assert_eq!(
        components["catalogIds"],
        json!([BASIC, "urn:portos:echo:a2ui:catalog:v1"])
    );
    let names: Vec<_> = components["components"]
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
    assert_eq!(
        &names[names.len() - 3..],
        &[json!("Timer"), json!("CameraView"), json!("CameraStream")]
    );
    let text = &components["components"][0]["properties"]["properties"]["component"];
    assert_eq!(text, &json!({"const":"Text"}));
    let extra = world.send(GENERATIVE_UI, "get-components", json!({"all":true})).await;
    assert_eq!(extra, invalid("/all"));
}

#[tokio::test]
async fn the_capabilities_list_every_interface_with_the_screen_configured_from_the_catalogs() {
    let world = world().await;
    let capabilities = commands::capabilities(&world.screen).await;
    assert!(capability::within_bounds(&capabilities));
    let capabilities = serde_json::to_value(capabilities).unwrap();
    let interfaces = "speaker snapshot assistant-session generative-ui facial-expression connectivity";
    let interfaces: Vec<_> = interfaces.split(' ').collect();
    assert_eq!(capabilities.as_array().unwrap().len(), interfaces.len());
    for (capability, name) in capabilities.as_array().unwrap().iter().zip(&interfaces) {
        assert_eq!(capability["name"], format!("{CAPABILITY_PREFIX}{name}"));
    }
    let speaker = json!({"name":format!("{CAPABILITY_PREFIX}speaker"),"version":"1.0"});
    assert_eq!(capabilities[0], speaker, "no configuration");
    let ui = &capabilities[3]["configuration"];
    assert_eq!(ui["catalogVersion"], "1.0");
    assert_eq!(ui["catalogIds"], json!([BASIC, "urn:portos:echo:a2ui:catalog:v1"]));
    assert_eq!(ui["maxPayloadBytes"], 49_152);
    assert_eq!(
        ui["display"],
        json!({"widthPx":1280,"heightPx":800,"widthDp":960,"heightDp":600,"density":4.0 / 3.0,
            "safeAreaInsetDp":0,"viewingDistance":"ARM_LENGTH"})
    );
    let names = "Text Image Icon Video AudioPlayer Row Column List Card Tabs Modal Divider Button TextField \
        CheckBox ChoicePicker Slider DateTimeInput Gallery WebVideo Timer CameraView CameraStream";
    assert_eq!(
        ui["supportedComponents"],
        json!(names.split_whitespace().collect::<Vec<_>>()),
        "names only; descriptors answer get-components"
    );
    assert!(ui.get("components").is_none());
    assert_eq!(
        capabilities[4]["configuration"],
        json!({"supportedExpressions":["HAPPY","NEUTRAL"]}),
        "only the faces the pack draws, and NEUTRAL"
    );
}

#[test]
fn the_configurations_stay_inside_port_os_bounds() {
    let faces = FacialExpressionConfiguration {
        supported_expressions: Expression::ALL.to_vec(),
    };
    for map in [false, true] {
        let components = generative_ui(map);
        // Every catalog component fits: none is dropped for the 32-component bound.
        assert_eq!(components.components.len(), NAMES.len() - usize::from(!map));
        assert_eq!(
            components.components.iter().any(|component| component.name == "Map"),
            map
        );
        assert!(components.within_bounds() && faces.within_bounds());
        let ui = Configuration::GenerativeUi(components.configuration());
        let all = [
            RouteInterface::new(GENERATIVE_UI, Some(ui)),
            RouteInterface::new(FACIAL_EXPRESSION, Some(Configuration::FacialExpression(faces.clone()))),
        ];
        let identity = wire::RouteIdentity {
            device_id: "5e1ec7ed-0000-4000-8000-00000000ec40",
            device_name: "Hall Echo",
            model: echo_contracts::endpoint::ECHO_MODEL,
        };
        assert!(wire::declaration_within_bounds(
            &wire::declaration(identity, &all),
            &all
        ));
    }
}
