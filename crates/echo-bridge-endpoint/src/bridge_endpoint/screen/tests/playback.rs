//! T3 offline Port OS command and observation tests. The synthetic page reports
//! progress over loopback, but never opens the relay path it receives.
use super::*;
use media::{INTERFACE, PAUSE, PLAY, PLAY_URI, Playback, STOP, State};

const TRACK: &str = "https://media.example.com/track.mp3?signature=never-log-this"; // lint-rules: allow-literal inert signed-URI fixture, never fetched

#[tokio::test]
async fn invalid_or_protected_media_does_not_replace_the_open_surface_or_echo_a_url() {
    let world = world().await;
    show_video(&world).await;
    for uri in [
        "https://127.0.0.1/a",
        "https://localhost/stream",
        "file:///private",
        "https://user:key@localhost/stream", // lint-rules: allow-literal parser rejects userinfo before playback
        "https://bad..label.local/track",    // lint-rules: allow-literal inert malformed host
    ] {
        let result = world.send(INTERFACE, PLAY_URI, json!({"uri":uri})).await;
        assert_eq!(result, invalid("/uri"));
    }
    for body in [
        json!([TRACK, null, "FILE", 0]),
        json!({"uri":TRACK,"title":null}),
        json!({"uri":TRACK,"title":TRACK}),
        json!({"uri":TRACK,"title":"a".repeat(257)}),
        json!({"uri":TRACK,"title":"first\nsecond"}),
        json!({"uri":TRACK,"sourceType":"LIVE"}),
        json!({"uri":TRACK,"sourceType":"LIVE_STREAM","offsetInMilliseconds":100}),
        json!({"uri":TRACK,"offsetInMilliseconds":-1}),
        json!({"uri":TRACK,"offsetInMilliseconds":2_147_483_648_u64}),
        json!({"uri":TRACK,"authorization":"never-log-this"}),
    ] {
        let result = world.send(INTERFACE, PLAY_URI, body).await;
        assert_eq!(result["error"]["code"], "INVALID_REQUEST");
        assert!(!result.to_string().contains("never-log-this"));
    }
    let protected = world.send(INTERFACE, PLAY_URI, json!({"uri":TRACK,"drm":{}})).await;
    assert_eq!(protected, refused("NOT_SUPPORTED"));
    assert_eq!(world.a2ui.shown().await.unwrap().id, "clip");
    assert!(
        !std::fs::read_to_string(&world.trace)
            .unwrap()
            .contains("never-log-this")
    );
}

async fn show_video(world: &World) {
    let video = json!([{"version":"1.0","createSurface":{"surfaceId":"clip",
        "catalogId":"urn:portos:echo:a2ui:catalog:v1","components":[{"id":"root","component":"WebVideo",
            "provider":"youtube","videoId":"synthetic01"}]}}]);
    let shown = world
        .send(GENERATIVE_UI, "show-surface", json!({"surfaceId":"clip","a2ui":video}))
        .await;
    assert_eq!(shown["surface"]["visible"], true);
}

struct Page {
    client: reqwest::Client,
    origin: String,
    events: reqwest::Response,
}

impl Page {
    async fn attach(world: &World) -> Self {
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let origin = format!("http://{}", world.server.bound_addr); // lint-rules: allow-literal loopback screen server
        let events = client
            .get(format!("{origin}/events?token=synthetic-endpoint-pair&playback=1"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        Self { client, origin, events }
    }

    async fn command(&mut self) -> Value {
        let mut text = String::new();
        loop {
            let chunk = self.events.chunk().await.unwrap().unwrap();
            text.push_str(&String::from_utf8_lossy(&chunk));
            if let Some((_, frame)) = text.split_once("event: playback\n")
                && let Some((line, _)) = frame.split_once('\n')
                && let Some(data) = line.strip_prefix("data: ")
            {
                return serde_json::from_str(data).unwrap();
            }
        }
    }

    async fn acknowledge(
        &mut self,
        world: &World,
        name: &str,
        body: Value,
        state: State,
        position: u64,
    ) -> (Value, Value) {
        let encode = |report| serde_json::to_value(wire::message("synthetic-device", &report)).unwrap();
        let reply = prepare(&world.screen, Some(&world.log), (INTERFACE, name), body, encode);
        tokio::pin!(reply);
        // A response before the page acknowledges its action cannot establish playback.
        let event = tokio::select! {
            event = self.command() => event,
            early = &mut reply => return (early, Value::Null),
        };
        assert_eq!(event["command"]["action"], name);
        let (sent, ()) = tokio::join!(reply, self.observe(&event["id"], 1, state, position));
        (sent, event)
    }

    async fn observe(&self, id: &Value, sequence: u64, state: State, position: u64) {
        let response = self
            .client
            .post(format!(
                "{}/_screen/playback?token=synthetic-endpoint-pair",
                self.origin
            ))
            .header("Origin", &self.origin)
            .json(&json!({"id":id,"sequence":sequence,"state":state,"positionMs":position}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 204);
    }
}

#[tokio::test]
async fn a_page_observation_answers_the_same_command_and_feeds_later_progress() {
    let world = world().await;
    let mut page = Page::attach(&world).await;
    let mut observed = world.screen.playback().unwrap();
    assert_eq!(*observed.borrow_and_update(), Playback::default());
    show_video(&world).await;
    let request = json!({"uri":TRACK,"title":"Station","offsetInMilliseconds":1000});
    let (sent, event) = page.acknowledge(&world, PLAY_URI, request, State::Playing, 1350).await;
    assert_eq!(event["command"]["offsetInMilliseconds"], 1000);
    assert!(
        event["command"]["uri"]
            .as_str()
            .unwrap()
            .starts_with("/_screen/playback/")
    );
    assert!(!event.to_string().contains("never-log-this"));
    assert_eq!(sent["header"]["name"], "attribute-report");
    assert_eq!(sent["context"], json!({"correlationToken":"request-1"}));
    let attributes = &sent["payload"]["items"][0]["attributes"];
    assert_eq!(attributes[0]["name"], "playback-state");
    assert_eq!(attributes[0]["value"], json!({"value":"PLAYING"}));
    assert_eq!(attributes[1]["name"], "now-playing");
    assert_eq!(
        attributes[1]["value"],
        json!({"active":true,"name":"Station","positionMs":1350})
    );
    assert!(attributes[0]["sampledAt"].is_string());
    assert!(world.a2ui.shown().await.is_none());
    assert!(!sent.to_string().contains("never-log-this"));
    assert!(
        !std::fs::read_to_string(&world.trace)
            .unwrap()
            .contains("never-log-this")
    );
    assert_eq!(observed.borrow_and_update().position_ms, Some(1350));
    page.observe(&event["id"], 2, State::Playing, 2750).await;
    assert!(observed.has_changed().unwrap());
    assert_eq!(observed.borrow_and_update().position_ms, Some(2750));
}

#[tokio::test]
async fn native_controls_report_pause_resume_and_stop_without_closing_a_card() {
    let world = world().await;
    let mut page = Page::attach(&world).await;
    let card = json!({"surfaceId":"dinner","a2ui":card("dinner")});
    world.send(GENERATIVE_UI, "show-surface", card).await;
    for (name, body, state, position) in [
        (PLAY_URI, json!({"uri":TRACK}), State::Playing, 250),
        (PAUSE, json!({}), State::Paused, 250),
        (PLAY, json!({}), State::Playing, 950),
        (STOP, json!({}), State::Stopped, 950),
    ] {
        let (sent, event) = page.acknowledge(&world, name, body, state, position).await;
        assert_eq!(event["command"]["action"], name);
        assert_eq!(sent["header"]["name"], "attribute-report");
        assert_eq!(sent["context"], json!({"correlationToken":"request-1"}));
        let attributes = &sent["payload"]["items"][0]["attributes"];
        assert_eq!(attributes[0]["value"], json!({"value":state}));
        if state == State::Stopped {
            assert_eq!(attributes[1]["value"], json!({"active":false}));
        } else {
            assert_eq!(attributes[1]["value"], json!({"active":true,"positionMs":position}));
        }
    }
    assert_eq!(world.a2ui.shown().await.unwrap().id, "dinner");
}

#[tokio::test]
async fn the_local_voice_tool_plays_an_explicit_audio_url_and_controls_the_active_player() {
    let world = world().await;
    let mut page = Page::attach(&world).await;
    let spec = world
        .a2ui
        .specs()
        .into_iter()
        .find(|spec| spec.name == "screen_control")
        .unwrap();
    let actions = spec.input_schema["properties"]["action"]["enum"].as_array().unwrap();
    assert!(actions.contains(&json!("play_uri")) && actions.contains(&json!("stop")));
    let invalid = json!({"action":"play_uri","uri":"https://localhost/private"});
    let error = world.a2ui.call_tool("screen_control", &invalid).await.unwrap();
    assert_eq!(error.content["error"], "INVALID_REQUEST");
    for (args, action, state, position, description) in [
        (
            json!({"action":"play_uri","uri":TRACK}),
            PLAY_URI,
            State::Playing,
            200,
            "native audio (playing)",
        ),
        (
            json!({"action":"pause"}),
            PAUSE,
            State::Paused,
            350,
            "native audio (paused)",
        ),
        (
            json!({"action":"play"}),
            PLAY,
            State::Playing,
            680,
            "native audio (playing)",
        ),
        (json!({"action":"stop"}), STOP, State::Stopped, 710, "nothing"),
    ] {
        let call = world.a2ui.call_tool("screen_control", &args);
        tokio::pin!(call);
        let event = tokio::select! {
            event = page.command() => event,
            _ = &mut call => Value::Null,
        };
        assert_eq!(event["command"]["action"], action);
        let (result, ()) = tokio::join!(call, page.observe(&event["id"], 1, state, position));
        let result = result.unwrap();
        assert_eq!(result.content["component"], "Audio");
        assert_eq!(result.content["media"], json!(state));
        assert!(!result.content.to_string().contains("never-log-this"));
        assert_eq!(world.a2ui.screen_now().await, description);
    }
    assert!(
        !std::fs::read_to_string(&world.trace)
            .unwrap()
            .contains("never-log-this")
    );
}
