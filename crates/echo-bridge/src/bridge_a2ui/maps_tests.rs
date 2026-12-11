use super::*;
use crate::bridge_trace::Trace;
use std::time::UNIX_EPOCH;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::mpsc,
};

const KEY: &str = "fake-maps-key";
const ANSWER: &str = r#"{"routes":[{"duration":"1500s","distanceMeters":18000,
    "polyline":{"encodedPolyline":"_p~iF~ps|U_ulLnnqC"},
    "legs":[{"startLocation":{"latLng":{"latitude":38.5,"longitude":-120.2}},
             "endLocation":{"latLng":{"latitude":40.7,"longitude":-120.95}}}]}]}"#;

/// One request to a loopback Routes server, as it arrived.
struct Seen {
    head: String,
    body: Value,
}

/// A fake Routes API that answers `status` and `body` to every request.
async fn routes(status: &'static str, body: &'static str) -> (String, mpsc::UnboundedReceiver<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let origin = format!("http://{address}"); // lint-rules: allow-literal the bound loopback address
    let (seen, requests) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut bytes = Vec::new();
            let mut buffer = [0; 4096];
            let (head, length) = loop {
                let read = stream.read(&mut buffer).await.unwrap();
                bytes.extend_from_slice(&buffer[..read]);
                let text = String::from_utf8_lossy(&bytes).into_owned();
                if let Some(end) = text.find("\r\n\r\n") {
                    let length = text[..end]
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(str::to_owned)
                        })
                        .map_or(0, |value| value.trim().parse::<usize>().unwrap());
                    if bytes.len() >= end + 4 + length {
                        break (text[..end].to_owned(), length);
                    }
                }
            };
            let sent = serde_json::from_slice(&bytes[bytes.len() - length..]).unwrap();
            let _ = seen.send(Seen { head, body: sent });
            let reply = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(reply.as_bytes()).await.unwrap();
        }
    });
    (origin, requests)
}

fn config(origin: &str, home: Option<&str>) -> MapsConfig {
    let toml = format!(
        "{}\n[maps]\ngoogle_api_key='{KEY}'\nroutes_url='{origin}'\n{}",
        include_str!("../../../../examples/bridge.echo.toml"),
        home.map_or_else(String::new, |home| format!("home='{home}'\n"))
    );
    echo_config::BridgeConfig::from_toml_str(&toml).unwrap().maps
}

struct World {
    a2ui: A2ui,
    server: echo_screen_server::ScreenServer,
    trace: std::path::PathBuf,
    _states: mpsc::Sender<echo_screen_contract::UiState>,
    _root: tempfile::TempDir,
}

async fn world(maps: Option<&MapsConfig>) -> World {
    // The server stops when its state sender is gone; the world keeps it.
    let (states, receiver) = mpsc::channel(1);
    let server = echo_screen_server::serve(
        ([127, 0, 0, 1], 0).into(),
        Secret::new("synthetic-maps-pair".into()),
        receiver,
    )
    .await
    .unwrap();
    let a2ui = A2ui::new(server.a2ui(), 300);
    if let Some(maps) = maps {
        a2ui.configure_maps(maps).await;
    }
    let root = tempfile::tempdir().unwrap();
    let trace = root.path().join("trace");
    a2ui.attach_trace(Trace::open(&trace, "api_key").unwrap());
    // As a call with a page attached is offered the screen tools.
    a2ui.offered();
    World {
        a2ui,
        server,
        trace,
        _states: states,
        _root: root,
    }
}

impl World {
    fn lines(&self) -> Vec<String> {
        std::fs::read_to_string(&self.trace)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn rows(&self, event: &str) -> Vec<Value> {
        self.lines()
            .iter()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|row| row["event"] == event)
            .map(|row| json!({ "status": row["status"], "travel": row["travel"], "map": row["map"] }))
            .collect()
    }

    async fn settings(&self) -> Value {
        let address = self.server.bound_addr;
        let path = "/a2ui/settings?token=synthetic-maps-pair";
        let url = format!("http://{address}{path}"); // lint-rules: allow-literal the loopback screen server
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        client.get(url).send().await.unwrap().json().await.unwrap()
    }
}

#[tokio::test]
async fn without_a_key_neither_map_nor_maps_route_is_offered() {
    let world = world(None).await;
    assert!(!world.a2ui.maps_offered());
    let names: Vec<String> = world.a2ui.specs().into_iter().map(|spec| spec.name).collect();
    assert_eq!(
        names,
        ["screen_render", "screen_close", "screen_control", "show_self_view"]
    );
    let refused = world
        .a2ui
        .call_tool(MAPS_ROUTE, &json!({ "destination": "52.5,13.4" }))
        .await
        .unwrap();
    assert!(refused.is_error);
    assert_eq!(refused.content["error"], "no_key");
    assert_eq!(world.settings().await, json!({}));
    let map = json!({ "messages": [{ "version": "1.0", "createSurface": { "surfaceId": "route",
        "catalogId": echo_screen_contract::a2ui::ECHO_CATALOG_ID,
        "components": [{ "id": "root", "component": "Map", "center": { "lat": 1.0, "lng": 2.0 } }] } }] });
    let render = world.a2ui.call_tool(super::super::tools::RENDER, &map).await.unwrap();
    assert!(render.is_error);
    assert_eq!(render.content["error"], "not_offered");
    assert!(
        render.content["detail"]
            .as_str()
            .unwrap()
            .contains("Map is not offered")
    );
    assert_eq!(
        world.rows("a2ui.catalog"),
        [json!({ "status": null, "travel": null, "map": false })]
    );
    assert_eq!(
        world.rows("maps.route"),
        [json!({ "status": "no_key", "travel": "drive", "map": null })]
    );
}

#[tokio::test]
async fn a_route_sends_the_key_in_a_header_and_answers_a_summary() {
    let (origin, mut seen) = routes("200 OK", ANSWER).await;
    let world = world(Some(&config(&origin, Some("52.52,13.40")))).await;
    assert!(world.a2ui.maps_offered());
    assert!(world.a2ui.specs().iter().any(|spec| spec.name == MAPS_ROUTE));
    assert_eq!(world.settings().await, json!({ "maps_key": KEY }));
    let maps = world.a2ui.maps().unwrap();
    // 2026-11-21T09:41:00Z, the page's fixed clock.
    let now = UNIX_EPOCH + Duration::from_mins(29_920_901);
    let answer = maps
        .route(&json!({ "destination": "Synthetic Street 1" }), now)
        .await
        .map_err(|refusal| refusal.detail)
        .unwrap();
    let request = seen.recv().await.unwrap();
    let request_line = request.head.lines().next().unwrap();
    assert_eq!(request_line, "POST /directions/v2:computeRoutes HTTP/1.1");
    assert!(!request_line.contains(KEY));
    let headers = request.head.to_ascii_lowercase();
    assert!(headers.contains(&format!("x-goog-api-key: {KEY}")), "{headers}");
    assert!(headers.contains("x-goog-fieldmask: routes.duration,"));
    assert_eq!(
        request.body,
        json!({
            "origin": { "location": { "latLng": { "latitude": 52.52, "longitude": 13.4 } } },
            "destination": { "address": "Synthetic Street 1" },
            "travelMode": "DRIVE",
            "routingPreference": "TRAFFIC_AWARE",
            "units": "METRIC",
        })
    );
    assert_eq!(
        answer["summary"],
        json!({ "duration": "25 min", "distance": "18 km", "arriveBy": "2026-11-21T10:06:00Z" })
    );
    assert_eq!(
        answer["route"],
        json!({ "polyline": "_p~iF~ps|U_ulLnnqC", "mode": "drive" })
    );
    assert_eq!(answer["markers"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_route_through_the_tool_traces_its_status_and_travel_only() {
    let (origin, mut seen) = routes("200 OK", ANSWER).await;
    let world = world(Some(&config(&origin, Some("52.52,13.40")))).await;
    let walked = world
        .a2ui
        .call_tool(
            MAPS_ROUTE,
            &json!({ "destination": "Synthetic Street 1", "mode": "walk" }),
        )
        .await
        .unwrap();
    assert!(!walked.is_error);
    assert_eq!(seen.recv().await.unwrap().body["travelMode"], "WALK");
    assert_eq!(
        world.rows("a2ui.catalog"),
        [json!({ "status": null, "travel": null, "map": true })]
    );
    assert_eq!(
        world.rows("maps.route"),
        [json!({ "status": "ok", "travel": "walk", "map": null })]
    );
    for line in world.lines() {
        for value in [
            KEY,
            "Synthetic",
            "52.52",
            "13.4",
            "_p~iF",
            "25 min",
            "18 km",
            "computeRoutes",
        ] {
            assert!(!line.contains(value), "{line} holds {value}");
        }
    }
}

#[tokio::test]
async fn a_refused_or_unreadable_route_is_failed_without_the_key() {
    let (origin, _seen) = routes("403 Forbidden", r#"{"error":{"message":"synthetic"}}"#).await;
    let world = world(Some(&config(&origin, None))).await;
    let no_origin = world
        .a2ui
        .call_tool(MAPS_ROUTE, &json!({ "destination": "x" }))
        .await
        .unwrap();
    assert_eq!(no_origin.content["error"], "no_origin");
    let refused = world
        .a2ui
        .call_tool(MAPS_ROUTE, &json!({ "destination": "x", "origin": "y" }))
        .await
        .unwrap();
    assert!(refused.is_error);
    assert_eq!(refused.content["error"], "refused");
    assert!(!refused.content.to_string().contains(KEY));
    for bad in [
        json!({}),
        json!({ "destination": "  " }),
        json!({ "destination": "x", "mode": "fly" }),
        json!({ "destination": "x", "extra": 1 }),
    ] {
        let result = world.a2ui.call_tool(MAPS_ROUTE, &bad).await.unwrap();
        assert_eq!(result.content["error"], "arguments", "{bad}");
    }
    assert_eq!(world.rows("maps.route").len(), 6);
    assert!(world.rows("maps.route").iter().all(|row| row["status"] == "failed"));
}

#[test]
fn durations_and_distances_read_at_a_glance() {
    for (seconds, text) in [
        (0, "1 min"),
        (89, "1 min"),
        (1500, "25 min"),
        (3600, "1 h"),
        (3900, "1 h 5 min"),
    ] {
        assert_eq!(duration(seconds), text);
    }
    for (meters, text) in [
        (850, "850 m"),
        (1000, "1.0 km"),
        (8440, "8.4 km"),
        (9960, "10 km"),
        (18_000, "18 km"),
    ] {
        assert_eq!(distance(meters), text);
    }
    assert_eq!(waypoint("52.52, 13.40")["location"]["latLng"]["latitude"], 52.52);
    assert_eq!(
        waypoint("Synthetic Street 1, Town")["address"],
        "Synthetic Street 1, Town"
    );
    assert_eq!(waypoint("95,10")["address"], "95,10");
}

#[tokio::test]
async fn the_screen_skill_names_map_only_with_a_key() {
    let without = world(None).await.a2ui.skill();
    assert_eq!(without.name, "echo-screen");
    for text in [&without.description, &without.body] {
        assert!(!text.contains("Map") && !text.contains("maps_route"), "{text}");
    }
    assert!(without.body.contains("Gallery") && without.body.contains("og:image"));
    let (origin, _seen) = routes("200 OK", ANSWER).await;
    let with = world(Some(&config(&origin, None))).await.a2ui.skill();
    assert!(with.description.contains("Map"));
    assert!(with.body.contains("maps_route") && with.body.contains("\"component\":\"Map\""));
}
