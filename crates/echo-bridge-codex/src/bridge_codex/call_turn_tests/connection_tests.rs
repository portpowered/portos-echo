//! T1: each call renders the saved connections into the app server's config
//! before `thread/start` and declares their namespaces (MCP connections, Task
//! 3); with `ChatGPT` sign-in the `ChatGPT` connectors' too (Task 11).
use super::*;
use std::collections::BTreeSet;

const EXAMPLE: &str = include_str!("../../../../../examples/bridge.example.toml");
const NOTION_URL: &str = "https://mcp.notion.com/mcp"; // lint-rules: allow-literal catalog URL fixture, never contacted
const USER_URL: &str = "https://mcp.example.test/mcp"; // lint-rules: allow-literal synthetic connection fixture, never contacted

/// The example config with a home whose `settings.toml` holds `overlay`.
fn config_with(home: &std::path::Path, overlay: &str) -> echo_config::BridgeConfig {
    std::fs::write(home.join("settings.toml"), overlay).unwrap();
    let text = format!("{EXAMPLE}\n[home]\ndir = '{}'\n", home.display());
    echo_config::BridgeConfig::from_toml_str(&text).unwrap()
}

fn trace_call<'a>(
    io: &'a mut Io,
    root: &std::path::Path,
) -> Call<'a, tokio::io::ReadHalf<tokio::io::DuplexStream>, tokio::io::WriteHalf<tokio::io::DuplexStream>> {
    let mut call = Call::new(io);
    let trace = crate::bridge_trace::Trace::open(&root.join("trace"), "chatgpt").unwrap();
    let catalog = echo_delegation::codex_dispatch::Catalog::new(vec![], &[]).unwrap();
    call.tool_trace = Some(crate::bridge_trace::ToolTrace::new(trace, &catalog));
    call
}

/// Answer the batch write and the reload; return the written edits.
async fn rendered(server: &mut Server) -> Value {
    let write_request = read(server).await;
    assert_eq!(write_request["method"], "config/batchWrite");
    write(server, json!({"id":write_request["id"],"result":{"status":"ok"}})).await;
    let reload = read(server).await;
    assert_eq!(reload["method"], "config/mcpServer/reload");
    write(server, json!({"id":reload["id"],"result":{}})).await;
    write_request["params"].clone()
}

/// Answer `app/installed` (the snapshot, no thread, no refresh) with `apps`.
async fn installed(server: &mut Server, apps: Value) {
    let request = read(server).await;
    assert_eq!(request["method"], "app/installed");
    assert_eq!(request["params"], json!({}));
    write(server, json!({"id":request["id"],"result":{"apps":apps}})).await;
}

const CURATED: [&str; 4] = [
    "mcp__codex_apps__gmail",
    "mcp__codex_apps__google_calendar",
    "mcp__codex_apps__google_drive",
    "mcp__codex_apps__notion",
];

/// Every catalog name, which each call declares, and `saved`.
fn device_names(saved: &[&str]) -> BTreeSet<String> {
    echo_config::connection_catalog()
        .iter()
        .map(|entry| entry.name.clone())
        .chain(saved.iter().map(|name| (*name).to_owned()))
        .collect()
}

/// The namespaces of a call: the built-in ones, `saved` with the catalog, `apps`.
fn declared(saved: &[&str], apps: &[&str]) -> Value {
    let devices = device_names(saved).into_iter().map(|name| format!("mcp__{name}"));
    let mut all = vec!["web".to_owned(), "functions".to_owned()];
    all.extend(devices);
    all.extend(apps.iter().map(|name| (*name).to_owned()));
    json!(all)
}

fn assert_installed_namespaces(params: &Value) {
    let apps = [
        &CURATED[..],
        &[
            "mcp__codex_apps__spoof_mail",
            "mcp__codex_apps__team_calendar",
            "image_gen",
        ],
    ]
    .concat();
    assert_eq!(namespaces(params), &declared(&[], &apps));
}

fn curated() -> Vec<&'static str> {
    [&CURATED[..], &["image_gen"]].concat()
}

/// With `ChatGPT` sign-in the trace under `root` holds one `call.apps_declared`
/// row: names only, as the runner's tool rows spell them, each once, so a
/// wrong-service call shows whether the named one was declared. Else none.
fn assert_apps_traced(root: &std::path::Path, signed_in: bool) {
    let rows: Vec<Value> = std::fs::read_to_string(root.join("trace"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == "call.apps_declared")
        .map(|row| json!({"apps":row["apps"],"count":row["count"]}))
        .collect();
    let apps = [
        "gmail",
        "google_calendar",
        "google_drive",
        "notion",
        "spoof_mail",
        "team_calendar",
    ];
    let expected = if signed_in {
        vec![json!({"apps":apps,"count":6})]
    } else {
        vec![]
    };
    assert_eq!(rows, expected);
}

fn namespaces(params: &Value) -> &Value {
    &params["config"]["features.code_mode.direct_only_tool_namespaces"]
}

#[tokio::test(start_paused = true)]
async fn call_start_writes_saved_connections_before_thread_start() {
    let root = tempfile::tempdir().unwrap();
    let overlay = format!(
        "[[connections]]\nname = 'docs'\nurl = '{USER_URL}'\napproval = 'read_only'\n\n[[connections]]\nname = 'notion'\n"
    );
    let config = config_with(root.path(), &overlay);
    let (mut io, mut server) = fixture();
    let client = async {
        let mut call = trace_call(&mut io, root.path());
        let options = Options {
            connections: Some(&config),
            ..options()
        };
        call.start(&options, vec![], "fixture-offer", deadline()).await.unwrap();
        let names = call.tool_trace.as_ref().unwrap().connection_names().clone();
        assert_eq!(names, device_names(&["docs"]));
        call.stop(deadline()).await.unwrap();
    };
    let remote = async {
        let edits = rendered(&mut server).await;
        assert_eq!(
            edits,
            json!({"edits":[
                {"keyPath":"mcp_servers","mergeStrategy":"replace","value":{
                    "docs":{"url":USER_URL,"default_tools_approval_mode":"writes"},
                    "notion":{"url":NOTION_URL,"default_tools_approval_mode":"approve"}}},
                {"keyPath":"mcp_oauth_credentials_store","mergeStrategy":"replace","value":"file"},
                {"keyPath":"mcp_oauth_callback_port","mergeStrategy":"replace","value":8766},
                {"keyPath":"apps","mergeStrategy":"replace","value":{}},
                {"keyPath":"mcp_oauth_callback_url","mergeStrategy":"replace","value":null},
                {"keyPath":"mcp_oauth_client_metadata_url","mergeStrategy":"replace","value":null}
            ]})
        );
        installed(&mut server, json!([])).await;
        let params = start(&mut server).await;
        assert_eq!(params["config"].get("mcp_servers"), None);
        assert_eq!(namespaces(&params), &declared(&["docs"], &curated()));
        stop(&mut server).await;
    };
    tokio::join!(client, remote);
}

/// No saved list, or one the overlay rules refuse, renders no servers; the
/// catalog's namespaces are still declared so a connect needs only a reload.
#[tokio::test(start_paused = true)]
async fn call_start_without_saved_connections_clears_servers() {
    for overlay in ["", "[[connections]]\nname = 'Bad Name'\n"] {
        let root = tempfile::tempdir().unwrap();
        let config = config_with(root.path(), overlay);
        let (mut io, mut server) = fixture();
        let client = async {
            let mut call = trace_call(&mut io, root.path());
            let options = Options {
                connections: Some(&config),
                ..options()
            };
            call.start(&options, vec![], "fixture-offer", deadline()).await.unwrap();
            let names = call.tool_trace.as_ref().unwrap().connection_names().clone();
            assert_eq!(names, device_names(&[]));
            call.stop(deadline()).await.unwrap();
        };
        let remote = async {
            let edits = rendered(&mut server).await;
            assert_eq!(
                edits["edits"][0],
                json!({"keyPath":"mcp_servers","mergeStrategy":"replace","value":{}})
            );
            installed(&mut server, json!([])).await;
            let params = start(&mut server).await;
            assert_eq!(namespaces(&params), &declared(&[], &curated()));
            stop(&mut server).await;
        };
        tokio::join!(client, remote);
    }
}

/// A refused write fails the call before `thread/start`.
#[tokio::test(start_paused = true)]
async fn refused_connection_write_fails_before_thread_start() {
    let root = tempfile::tempdir().unwrap();
    let config = config_with(root.path(), "");
    let (mut io, mut server) = fixture();
    let client = async {
        let mut call = Call::new(&mut io);
        let options = Options {
            connections: Some(&config),
            ..options()
        };
        let result = call.start(&options, vec![], "fixture-offer", deadline()).await;
        assert_eq!(result, Err(Error::Unavailable));
    };
    let remote = async {
        let request = read(&mut server).await;
        assert_eq!(request["method"], "config/batchWrite");
        write(
            &mut server,
            json!({"id":request["id"],"error":{"code":-32600,"message":"fixture refusal"}}),
        )
        .await;
    };
    tokio::join!(client, remote);
}

/// With `ChatGPT` sign-in the Echo's connector settings are written and every
/// installed or saved connector is declared, less those turned off here; with
/// an API key neither happens.
#[tokio::test(start_paused = true)]
async fn chatgpt_apps_render_and_declare_only_with_chatgpt_sign_in() {
    let overlay = "[[connections]]\nname = 'connector_spoof'\nsource = 'chatgpt'\ndisplay_name = 'Spoof Mail'\n\n\
                   [[connections]]\nname = 'connector_drive'\nsource = 'chatgpt'\ndisplay_name = 'Google Drive'\n\
                   enabled = false\napproval = 'read_only'\n";
    let root = tempfile::tempdir().unwrap();
    let chatgpt = config_with(root.path(), overlay);
    let mut api_key = chatgpt.clone();
    api_key.live.mode = echo_config::LiveMode::ApiKey;
    for config in [&chatgpt, &api_key] {
        let signed_in = config.live.mode == echo_config::LiveMode::Chatgpt;
        let traced = tempfile::tempdir().unwrap();
        let (mut io, mut server) = fixture();
        let client = async {
            let mut call = trace_call(&mut io, traced.path());
            let options = Options {
                connections: Some(config),
                ..options()
            };
            call.start(&options, vec![], "fixture-offer", deadline()).await.unwrap();
            call.stop(deadline()).await.unwrap();
        };
        let remote = async {
            let edits = rendered(&mut server).await;
            let apps = edits["edits"]
                .as_array()
                .unwrap()
                .iter()
                .find(|edit| edit["keyPath"] == "apps");
            let params = if signed_in {
                assert_eq!(
                    apps.unwrap()["value"],
                    json!({"connector_spoof":{"enabled":true,"default_tools_approval_mode":"approve"},
                        "connector_drive":{"enabled":false,"default_tools_approval_mode":"writes"}})
                );
                installed(
                    &mut server,
                    json!([{"id":"connector_cal","runtimeName":"Team Calendar","enabled":true,"callable":true},
                        {"id":"connector_off","runtimeName":"Off App","enabled":false,"callable":false},
                        {"id":"connector_drive","runtimeName":"Drive Two","enabled":true,"callable":true}]),
                )
                .await;
                let params = start(&mut server).await;
                assert_installed_namespaces(&params);
                params
            } else {
                assert_eq!(apps, None);
                let params = start(&mut server).await;
                assert_eq!(namespaces(&params), &declared(&[], &[]));
                params
            };
            assert_eq!(params["config"].get("apps"), None);
            stop(&mut server).await;
        };
        tokio::join!(client, remote);
        assert_apps_traced(traced.path(), signed_in);
    }
}

/// `live.protocol = "realtime"` starts a Realtime API (v2) call with the
/// configured model and voice, the default minimal reasoning effort and no
/// initial items; the call reports it.
#[tokio::test(start_paused = true)]
async fn realtime_protocol_starts_v2_with_the_configured_model_and_voice() {
    let root = tempfile::tempdir().unwrap();
    let text = EXAMPLE.replace(
        "mode = \"chatgpt\"",
        "mode = \"api_key\"\nprotocol = \"realtime\"\nrealtime_voice = \"cedar\"",
    );
    let config = echo_config::BridgeConfig::from_toml_str(&text).unwrap();
    let (mut io, mut server) = fixture();
    let client = async {
        let mut call = Call::new(&mut io);
        call.setup_trace = Some(crate::bridge_trace::Trace::open(&root.path().join("trace"), "api_key").unwrap());
        assert_eq!(call.protocol(), echo_config::LiveProtocol::Live);
        let options = Options {
            connections: Some(&config),
            ..options()
        };
        assert_eq!(options.protocol(), echo_config::LiveProtocol::Realtime);
        call.start(&options, vec![], "fixture-offer", deadline()).await.unwrap();
        call.protocol()
    };
    let remote = async {
        rendered(&mut server).await;
        thread(&mut server).await;
        let request = read(&mut server).await;
        notification(
            &mut server,
            "thread/realtime/sdp",
            json!({"threadId":"thread-1","sdp":"fixture-answer"}),
        )
        .await;
        write(&mut server, json!({"id":request["id"],"result":{}})).await;
        request
    };
    let (protocol, request) = tokio::join!(client, remote);
    assert_eq!(protocol, echo_config::LiveProtocol::Realtime);
    assert_eq!(request["method"], "thread/realtime/start");
    assert_eq!(
        request["params"],
        json!({
            "threadId":"thread-1","outputModality":"audio","transport":{"type":"webrtc","sdp":"fixture-offer"},
            "version":"v2","model":"gpt-realtime-2.1","voice":"cedar","reasoningEffort":"minimal",
            "includeStartupContext":false,"clientManagedHandoffs":false,"prompt":"Live prompt",
            "audioInput":{
                "turn_detection":{"type":"server_vad","threshold":0.5,"silence_duration_ms":500,
                    "create_response":true,"interrupt_response":true},
                "noise_reduction":{"type":"near_field"}
            }
        })
    );
    let sent: Vec<Value> = std::fs::read_to_string(root.path().join("trace"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == "call.realtime_start_sent")
        .map(|row| json!([row["voice_source"], row["protocol"]]))
        .collect();
    assert_eq!(sent, [json!(["config", "realtime"])]);
}

/// `live.protocol = "live_api"` starts the public Live API with its own model,
/// voice and eagerness, and the prompt as its instructions alone; a typed start
/// closes the history as the user's item.
#[tokio::test(start_paused = true)]
async fn live_api_protocol_starts_the_public_route_with_its_own_settings() {
    let live = "mode = \"api_key\"\nprotocol = \"live_api\"\nlive_voice = \"cedar\"\nspeech_eagerness = \"high\"";
    let text = EXAMPLE.replace("mode = \"chatgpt\"", live);
    let config = echo_config::BridgeConfig::from_toml_str(&text).unwrap();
    let options = Options {
        connections: Some(&config),
        ..options()
    };
    let (mut io, _server) = fixture();
    let mut call = Call::new(&mut io);
    call.thread = Some("thread-1".into());
    let (start, fields) = call.realtime_params(&options, "fixture-offer").unwrap();
    let mut expected =
        echo_codex::codex_protocol::live_api_start("thread-1", "fixture-offer", "gpt-live-1.2", "cedar", "high", None);
    expected["prompt"] = "Live prompt".into();
    assert_eq!(start, expected);
    assert_eq!(fields, json!({"voice_source": "config", "protocol": "live_api"}));
    call.first_text = Some("typed".into());
    let (start, _) = call.realtime_params(&options, "fixture-offer").unwrap();
    assert_eq!(start["initialItems"], json!([{"role": "user", "text": "typed"}]));
}
