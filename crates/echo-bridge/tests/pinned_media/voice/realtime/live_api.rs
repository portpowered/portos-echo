//! T3: a public Live API call through the pinned app server and patch 0006:
//! the create body, the attached sideband, one transcript and one hand-off,
//! whose answer is spoken back. The hand-off carries no words, so the runner
//! gets the user's own from the transcript. The fake is `live_provider.py`.
use super::*;

const REQUEST: &str = "Turn on the kitchen lamp.";
const REPLY: &str = "The kitchen lamp is on.";

#[tokio::test]
async fn t3_pinned_live_api_call_attaches_and_hands_off() {
    if run_isolated(module_path!(), "t3_pinned_live_api_call_attaches_and_hands_off").await {
        return;
    }
    tokio::time::timeout(Duration::from_secs(25), Box::pin(journey()))
        .await
        .unwrap();
}

async fn journey() {
    let directory = tempfile::tempdir().unwrap();
    let config = pinned_config(directory.path());
    // An API key means the Live API when no protocol is written.
    let bridge = EXAMPLE.replace("mode = \"chatgpt\"", "mode = \"api_key\"");
    let bridge = BridgeConfig::from_toml_str(&bridge).unwrap();
    let (mut provider, mut input, mut output, routes) = start_script("live_provider.py").await;
    let (commands, receive) = mpsc::channel(2);
    let stopped = AtomicBool::new(false);
    let remote = remote(&mut input, &mut output, receive, &stopped);
    let (seen, (mut remote, _, _)) = tokio::join!(client(&config, &bridge, &routes, commands), remote);
    remote.close();
    assert_eq!(
        seen,
        [
            json!(["user", REQUEST]),
            json!("turn_completed"),
            json!(["reply", REPLY])
        ]
    );
    input.write_all(b"{\"snapshot\":true}\n").await.unwrap();
    let observed: Value = serde_json::from_str(&output.next_line().await.unwrap().unwrap()).unwrap();
    check_provider(&observed, &bridge);
    drop(input);
    assert!(provider.wait().await.unwrap().success());
    drop(api_home(&config).unwrap());
}

/// What the pinned server created, attached to and sent back.
fn check_provider(observed: &Value, bridge: &BridgeConfig) {
    let create = &observed["creates"][0];
    let session = &create["session"];
    assert_eq!(observed["creates"].as_array().map(Vec::len), Some(1), "{observed}");
    assert_eq!(create["transport"], json!({"type": "webrtc"}), "{observed}");
    assert_eq!(create["alpha"], Value::Null, "{observed}");
    assert_eq!(session["model"], json!(bridge.live.live_model), "{observed}");
    let voice = &session["audio"]["output"]["voice"];
    assert_eq!(*voice, json!(bridge.live.live_voice), "{observed}");
    assert_eq!(session["delegation"], json!({"type": "client"}), "{observed}");
    let instructions = session["instructions"].as_str().unwrap_or_default();
    assert!(instructions.contains("Live voice prompt"), "{observed}");
    assert_eq!((&observed["attached"], &observed["runner"]), (&json!(1), &json!(1)));
    assert_eq!(observed["spoken"], json!([["item_local", REPLY]]), "{observed}");
    assert_eq!(observed["external"], 0, "{observed}");
}

async fn client(
    config: &CodexConfig,
    bridge: &BridgeConfig,
    routes: &LocalRoutes,
    commands: mpsc::Sender<Remote>,
) -> Vec<Value> {
    let key = Secret::new("dummy-local-only".to_owned());
    let mut seen = Vec::new();
    let result = with_host_options(host_options(config, routes, &key), std::future::pending(), async |io| {
        let mut call = MediaCall::new(io, loopback_peer().await);
        let options = Options {
            prompt: "Live voice prompt",
            ..runner_options(bridge)
        };
        call.start(&options, vec![], Instant::now() + Duration::from_secs(10))
            .await?;
        assert_eq!(call.protocol(), LiveProtocol::LiveApi);
        audio_round_trip(&mut call).await;
        commands.send(Remote::Words).await.unwrap();
        while !seen.iter().any(|event: &Value| event[0] == "reply") {
            match call.next().await.unwrap().into_parts().0 {
                Some(Event::Transcript { role, text, done: true }) => seen.push(json!([role, text])),
                Some(Event::TurnCompleted { .. }) => seen.push(json!("turn_completed")),
                Some(Event::ReplyDone { text }) => seen.push(json!(["reply", text])),
                Some(Event::Closed) => unreachable!("the live call closed early: {seen:?}"),
                _ => (),
            }
        }
        commands.send(Remote::End).await.unwrap();
        commands.closed().await;
        call.close(Instant::now() + Duration::from_secs(3)).await?;
        Ok(())
    })
    .await;
    assert_eq!(result, Ok(()));
    // The user's turn ends a second after their last word, whenever the runner answers.
    seen.sort_by_key(|event| [event[0] == "reply", event == "turn_completed"]);
    seen
}
