use super::*;
use crate::bridge_trace::Trace;
use echo_contracts::secret::Secret;
use echo_screen_contract::a2ui::ActionReport;
use serde_json::{Value, json};
const BASIC: &str = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json"; // lint-rules: allow-literal A2UI basic catalog identifier, never fetched
const PICTURE: &str = "https://images.e2e.test/panda-1.png"; // lint-rules: allow-literal synthetic image URL, never fetched

struct World {
    a2ui: A2ui,
    server: echo_screen_server::ScreenServer,
    _states: mpsc::Sender<echo_screen_contract::UiState>,
    trace: std::path::PathBuf,
    _root: tempfile::TempDir,
}

async fn world(idle: u32) -> World {
    // The state sender stays open: a server whose states end drains its streams.
    let (states, receiver) = mpsc::channel(1);
    let server = echo_screen_server::serve(
        ([127, 0, 0, 1], 0).into(),
        Secret::new("synthetic-a2ui-pair".into()),
        receiver,
    )
    .await
    .unwrap();
    let a2ui = A2ui::new(server.a2ui(), idle);
    let root = tempfile::tempdir().unwrap();
    let trace = root.path().join("trace");
    a2ui.attach_trace(Trace::open(&trace, "api_key").unwrap());
    World {
        a2ui,
        server,
        _states: states,
        trace,
        _root: root,
    }
}

impl World {
    fn rows(&self, event: &str) -> Vec<Value> {
        std::fs::read_to_string(&self.trace)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|row| row["event"] == event)
            .collect()
    }

    async fn replay(&self) -> Vec<Value> {
        let store = self.a2ui.inner.store.lock().await;
        store
            .replay()
            .iter()
            .map(|message| serde_json::to_value(message).unwrap())
            .collect()
    }

    /// What a page opening now is replayed: the first `a2ui` event on a new stream.
    async fn served_replay(&self) -> Value {
        let address = self.server.bound_addr;
        let path = "/events?token=synthetic-a2ui-pair&a2ui=1";
        let url = format!("http://{address}{path}"); // lint-rules: allow-literal the loopback screen server
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut response = client.get(url).send().await.unwrap();
        let mut text = String::new();
        loop {
            let chunk = response.chunk().await.unwrap().unwrap();
            text.push_str(&String::from_utf8_lossy(&chunk));
            let mut lines = text.lines().skip_while(|line| line.trim_end() != "event: a2ui");
            if let Some(data) = lines.nth(1).and_then(|line| line.strip_prefix("data:"))
                && let Ok(message) = serde_json::from_str(data.trim())
            {
                return message;
            }
        }
    }

    async fn render(&self, messages: Value) -> (Value, bool) {
        let result = self
            .a2ui
            .call_tool(tools::RENDER, &json!({ "messages": messages }))
            .await
            .unwrap();
        (result.content, result.is_error)
    }
}

fn gallery(surface: &str) -> Value {
    json!([
        {"version":"1.0","createSurface":{"surfaceId":surface,"catalogId":BASIC,"dataModel":{"title":"Red pandas"}}},
        {"version":"1.0","updateComponents":{"surfaceId":surface,"components":[
            {"id":"root","component":"Column","children":["p0","p1","p2","p3"]},
            {"id":"p0","component":"Image","url":PICTURE},
            {"id":"p1","component":"Image","url":PICTURE},
            {"id":"p2","component":"Image","url":PICTURE},
            {"id":"p3","component":"Image","url":PICTURE}
        ]}}
    ])
}

fn action(name: &str, surface: &str, context: &Value) -> ClientMessage {
    ClientMessage::Action(ActionReport {
        name: name.into(),
        surface_id: surface.into(),
        source_component_id: "echo.page".into(),
        timestamp: "2026-11-21T09:41:00.000Z".into(),
        context: context.as_object().cloned().unwrap_or_default(),
        user_message: None,
        metadata: None,
    })
}

#[tokio::test]
async fn render_keeps_one_replayable_surface_and_traces_only_structure() {
    let world = world(300).await;
    assert_eq!(world.rows("a2ui.catalog"), Vec::<Value>::new(), "nothing offered yet");
    let (content, failed) = world.render(gallery("pandas")).await;
    assert_eq!((content, failed), (json!({"surface_id":"pandas"}), false));
    let replay = world.replay().await;
    assert_eq!(replay.len(), 1);
    assert_eq!(replay[0]["createSurface"]["components"].as_array().unwrap().len(), 5);
    assert_eq!(replay[0]["createSurface"]["dataModel"], json!({"title":"Red pandas"}));
    let surfaces = world.rows("a2ui.surface");
    assert_eq!(surfaces.len(), 1);
    assert_eq!(surfaces[0]["op"], "created");
    assert_eq!(surfaces[0]["components"], json!({"Column":1,"Image":4}));
    let sent: Vec<_> = world.rows("a2ui.sent").iter().map(|row| row["kind"].clone()).collect();
    assert_eq!(sent, [json!("createSurface"), json!("updateComponents")]);
    let tool = &world.rows("a2ui.tool")[0];
    assert_eq!(
        (tool["name"].clone(), tool["ok"].clone()),
        (json!("screen_render"), json!(true))
    );
    assert!(tool.get("error").is_none());
    let text = std::fs::read_to_string(&world.trace).unwrap();
    for secret in ["images.e2e.test", "panda-1", "Red pandas"] {
        assert!(!text.contains(secret), "the trace holds no value: {secret}");
    }
}

#[tokio::test]
async fn a_refused_batch_sends_nothing_and_names_the_error() {
    let world = world(300).await;
    let map = json!([{"version":"1.0","createSurface":{"surfaceId":"m","components":[
        {"id":"where","component":"Map","@catalogId":"urn:portos:echo:a2ui:catalog:v1",
         "center":{"lat":1.0,"lng":2.0},"zoom":3}]}}]);
    let open_url = json!([{"version":"1.0","createSurface":{"surfaceId":"o","catalogId":BASIC,"components":[
        {"id":"go","component":"Button","child":"l","action":{"functionCall":{"@call":"openUrl","args":{"url":PICTURE}}}},
        {"id":"l","component":"Text","text":"Open"}]}}]);
    let unknown = json!([{"version":"1.0","deleteSurface":{"surfaceId":"nowhere"}}]);
    let mut codes = Vec::new();
    for batch in [map, open_url, unknown] {
        let (content, failed) = world.render(batch).await;
        assert!(failed);
        codes.push((content["error"].clone(), content["at"].clone()));
    }
    assert_eq!(codes[0].0, "not_offered");
    assert_eq!(codes[1].0, "function");
    assert_eq!(codes[1].1, "openUrl");
    assert_eq!(codes[2], (json!("unknown_surface"), json!("messages[0]")));
    assert_eq!(world.replay().await, Vec::<Value>::new());
    assert_eq!(world.rows("a2ui.sent"), Vec::<Value>::new());
    let errors: Vec<_> = world
        .rows("a2ui.tool")
        .iter()
        .map(|row| row["error"]["code"].clone())
        .collect();
    assert_eq!(
        errors,
        [json!("not_offered"), json!("function"), json!("unknown_surface")]
    );
}

#[tokio::test]
async fn a_new_surface_replaces_the_open_one_and_close_reasons_are_traced() {
    let world = world(300).await;
    assert!(!world.a2ui.surface_open());
    world.render(gallery("one")).await;
    world.render(gallery("two")).await;
    assert!(world.a2ui.surface_open(), "a surface covers the screen");
    let close = world.a2ui.call_tool(tools::CLOSE, &json!({})).await.unwrap();
    assert!(!world.a2ui.surface_open());
    assert_eq!((close.content, close.is_error), (json!({"closed":"two"}), false));
    let again = world.a2ui.call_tool(tools::CLOSE, &json!({})).await.unwrap();
    assert_eq!(
        (again.content["error"].clone(), again.is_error),
        (json!("no_surface"), true)
    );
    let deleted: Vec<_> = world
        .rows("a2ui.surface")
        .iter()
        .filter(|row| row["op"] == "deleted")
        .map(|row| (row["surface_id"].clone(), row["reason"].clone()))
        .collect();
    assert_eq!(
        deleted,
        [(json!("one"), json!("replaced")), (json!("two"), json!("tool"))]
    );
}

#[tokio::test]
async fn the_page_closes_by_touch_drops_a_failed_render_and_stops_a_crash_loop() {
    let world = world(300).await;
    world.render(gallery("a")).await;
    world.a2ui.received(action("echo.close", "a", &json!({}))).await;
    assert_eq!(world.replay().await, Vec::<Value>::new());
    world.render(gallery("b")).await;
    world
        .a2ui
        .received(ClientMessage::Error(echo_screen_contract::a2ui::RendererError {
            code: "RENDER_FAILED".into(),
            message: "synthetic".into(),
            surface_id: Some("b".into()),
            path: None,
            function_call_id: None,
        }))
        .await;
    assert_eq!(
        world.replay().await,
        Vec::<Value>::new(),
        "a failed surface is not replayed"
    );
    world.render(gallery("c")).await;
    for _ in 0..2 {
        world.a2ui.received(action("echo.rendered", "c", &json!({}))).await;
    }
    assert_eq!(world.replay().await.len(), 1, "two draws are not a loop");
    world.a2ui.received(action("echo.rendered", "c", &json!({}))).await;
    assert_eq!(world.replay().await, Vec::<Value>::new());
    let reasons: Vec<_> = world
        .rows("a2ui.surface")
        .iter()
        .filter(|row| row["op"] == "deleted")
        .map(|row| row["reason"].clone())
        .collect();
    assert_eq!(reasons, [json!("touch"), json!("render_failed"), json!("crash_loop")]);
    let reports: Vec<_> = world
        .rows("a2ui.page")
        .iter()
        .map(|row| row["report"].clone())
        .collect();
    assert_eq!(reports[0], "render_failed");
    assert_eq!(reports.len(), 4);
    assert_eq!(world.rows("a2ui.action")[0]["routed"], "bridge");
}

#[tokio::test]
async fn a_touch_moves_a_bound_gallery_index_in_the_replay() {
    let world = world(300).await;
    let (_, failed) = world
        .render(
            json!([{"version":"1.0","createSurface":{"surfaceId":"g","dataModel":{"at":0},"components":[
            {"id":"root","component":"Gallery","@catalogId":"urn:portos:echo:a2ui:catalog:v1",
             "images":[{"url":PICTURE},{"url":PICTURE},{"url":PICTURE}],"index":{"@path":"/at"}}]}}]),
        )
        .await;
    assert!(!failed);
    world
        .a2ui
        .received(action("echo.gallery", "g", &json!({"index":2})))
        .await;
    let replay = world.replay().await;
    assert_eq!(replay[0]["createSurface"]["dataModel"], json!({"at":2}));
    // The screen server keeps it for a page that opens now; the touch sent nothing.
    assert_eq!(world.served_replay().await, replay[0]);
    let updated = world.rows("a2ui.surface");
    assert_eq!(updated.last().unwrap()["images"], 3);
}

#[tokio::test(start_paused = true)]
async fn an_untouched_surface_closes_after_the_idle_time() {
    let world = world(2).await;
    let (sender, messages) = mpsc::channel(4);
    let task = tokio::spawn(world.a2ui.clone().run(messages));
    world.render(gallery("idle")).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    sender
        .send(action("echo.gallery", "idle", &json!({"index":1})))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(world.replay().await.len(), 1, "a touch restarts the idle time");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(world.replay().await, Vec::<Value>::new());
    let last = world.rows("a2ui.surface").last().cloned().unwrap();
    assert_eq!(
        (last["op"].clone(), last["reason"].clone()),
        (json!("deleted"), json!("idle"))
    );
    task.abort();
}

const VIDEO: &str = r#"[{"version":"1.0","createSurface":{"surfaceId":"clip","components":[{"id":"root",
    "component":"WebVideo","@catalogId":"urn:portos:echo:a2ui:catalog:v1","provider":"youtube","videoId":"synthetic01"}]}}]"#;

#[tokio::test(start_paused = true)]
async fn a_playing_video_outlives_the_idle_time_and_closes_shortly_after_it_ends() {
    let world = world(2).await;
    let (sender, messages) = mpsc::channel(4);
    let task = tokio::spawn(world.a2ui.clone().run(messages));
    world.render(serde_json::from_str(VIDEO).unwrap()).await;
    let media = |state: &str| action("echo.media", "clip", &json!({ "state": state }));
    sender.send(media("playing")).await.unwrap();
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(world.replay().await.len(), 1, "playing media holds the idle close");
    for _ in 0..2 {
        sender.send(media("ended")).await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(4900)).await;
    assert_eq!(world.replay().await.len(), 1, "the end holds five seconds");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(world.replay().await, Vec::<Value>::new());
    let last = world.rows("a2ui.surface").last().cloned().unwrap();
    assert_eq!(
        (last["op"].clone(), last["reason"].clone()),
        (json!("deleted"), json!("ended"))
    );
    let ended = world
        .rows("a2ui.page")
        .iter()
        .filter(|row| row["report"] == "media_ended")
        .count();
    assert_eq!(ended, 2, "each report is traced; the first end sets the close");
    task.abort();
}

#[tokio::test]
async fn screen_control_answers_what_is_on_screen_and_refuses_what_it_cannot_do() {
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
    let (none, failed) = control("close").await;
    assert_eq!((none["error"].clone(), failed), (json!("no_surface"), true));
    world.render(serde_json::from_str(VIDEO).unwrap()).await;
    assert_eq!(control("next").await.0["error"], "no_gallery");
    let paused = json!({"surface_id":"clip","component":"WebVideo","sent":"media.pause","media":"paused"});
    assert_eq!(control("pause").await, (paused, false));
    assert_eq!(control("play").await.0["media"], "playing");
    assert_eq!(
        control("close").await,
        (json!({"closed":"clip","component":"WebVideo"}), false)
    );
    world.render(gallery("pandas")).await;
    assert_eq!(control("pause").await.0["error"], "no_media");
    let reason = world
        .rows("a2ui.surface")
        .iter()
        .find(|row| row["op"] == "deleted")
        .cloned()
        .unwrap();
    assert_eq!(reason["reason"], "voice");
    let screen = world.a2ui.call_skill().await;
    assert!(screen.runner.ends_with("\nScreen at call start: a surface."));
    assert!(screen.runner.contains("call screen_control first: close for stop"));
    assert!(
        screen
            .runner
            .contains("A question, such as what time is it, is never a request to end the call")
    );
    assert!(screen.voice.contains("say only a brief okay, never goodbye"));
}

#[tokio::test]
async fn an_action_goes_to_a_bound_call_and_is_refused_with_no_call_or_voice() {
    let world = world(300).await;
    world.render(gallery("recipe")).await;
    world
        .a2ui
        .received(action("next_step", "recipe", &json!({"from":1})))
        .await;
    let mut inbox = world.a2ui.inbox();
    inbox.bind(true);
    world
        .a2ui
        .received(action("next_step", "recipe", &json!({"from":1})))
        .await;
    let taken = inbox.recv().await;
    assert_eq!(
        taken.wake.text,
        r#"Screen action next_step on surface recipe. Context: {"from":1}. Screen data: {"title":"Red pandas"}"#
    );
    taken.settle(crate::bridge_wake::Settlement::Delivered);
    world.a2ui.received(action("next_step", "gone", &json!({}))).await;
    world.a2ui.received(action("next_step", "recipe", &json!({}))).await;
    inbox.bind(false);
    let routes: Vec<_> = world
        .rows("a2ui.action")
        .iter()
        .map(|row| row["routed"].clone())
        .collect();
    assert_eq!(
        routes,
        [
            json!("refused"),
            json!("delegation"),
            json!("refused"),
            json!("refused")
        ]
    );
    let text = std::fs::read_to_string(&world.trace).unwrap();
    assert!(!text.contains("Red pandas") && !text.contains("\"from\""));
}

#[test]
fn an_action_text_fits_a_session_s_first_text() {
    let report = |context: Value| ActionReport {
        name: "next_step".into(),
        surface_id: "recipe".into(),
        source_component_id: "next".into(),
        timestamp: "2026-11-21T09:41:00.000Z".into(),
        context: context.as_object().cloned().unwrap_or_default(),
        user_message: None,
        metadata: None,
    };
    let big = serde_json::Map::from_iter([("notes".to_owned(), json!("x".repeat(3000)))]);
    assert_eq!(
        route::text(&report(json!({"step":2})), &big),
        r#"Screen action next_step on surface recipe. Context: {"step":2}. Screen data: too large to include."#
    );
    assert_eq!(
        route::text(&report(json!({"notes":"x".repeat(3000)})), &big),
        "Screen action next_step on surface recipe. Context and screen data: too large to include."
    );
}

#[tokio::test]
async fn only_a_page_that_draws_a2ui_attaches_the_screen_tools() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let world = world(300).await;
    let addr = world.server.bound_addr;
    let open = |query: &'static str| async move {
        let mut socket = tokio::net::TcpStream::connect(addr).await.unwrap();
        let head = format!("GET /events?token=synthetic-a2ui-pair{query} HTTP/1.1\r\nHost: local\r\n\r\n");
        socket.write_all(head.as_bytes()).await.unwrap();
        let mut stream = BufReader::new(socket);
        let mut status = String::new();
        stream.read_line(&mut status).await.unwrap();
        assert_eq!(status.trim_end(), "HTTP/1.1 200 OK");
        stream
    };
    assert!(!world.a2ui.attached().await, "no page");
    let plain = open("").await;
    assert!(!world.a2ui.attached().await, "a page that does not draw A2UI");
    let page = open("&a2ui=1").await;
    assert!(world.a2ui.attached().await);
    world.a2ui.offered();
    let catalog = world.rows("a2ui.catalog");
    assert_eq!((catalog.len(), catalog[0]["map"].clone()), (1, json!(false)));
    drop((plain, page));
}

#[tokio::test]
async fn a_refused_embed_reaches_only_the_running_call() {
    let world = world(300).await;
    let refused = |surface: &str| {
        ClientMessage::Error(echo_screen_contract::a2ui::RendererError {
            code: "EMBED_REFUSED".into(),
            message: "synthetic".into(),
            surface_id: Some(surface.into()),
            path: None,
            function_call_id: None,
        })
    };
    world.render(gallery("video")).await;
    world.a2ui.received(refused("video")).await;
    let mut inbox = world.a2ui.inbox();
    inbox.bind(true);
    world.a2ui.received(refused("other")).await;
    world.a2ui.received(refused("video")).await;
    let note = inbox.recv().await;
    let prefix = "Screen note EMBED_REFUSED on surface video:";
    assert!(note.wake.text.starts_with(prefix));
    note.settle(crate::bridge_wake::Settlement::Delivered);
    inbox.bind(false);
    assert_eq!(
        world.rows("a2ui.action"),
        Vec::<Value>::new(),
        "a notice is not an action"
    );
    assert_eq!(world.rows("a2ui.page").len(), 3);
    assert!(
        world
            .rows("a2ui.page")
            .iter()
            .all(|row| row["report"] == "embed_refused")
    );
}
mod placement;
mod recipes;
mod route_witness;
mod scroll;
