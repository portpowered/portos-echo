//! Component T3: verified pin, production host/auth/media, local provider only.
use super::*;
use echo_bridge::{
    bridge_codex::{HostOptions, with_host_options},
    bridge_operator::LocalRoutes,
};
use echo_config::{CodexConfig, LiveMode};
use echo_contracts::secret::Secret;
use std::{path::Path, process::Stdio};
use tokio::{
    io::Lines,
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::mpsc,
};
mod auth;
mod daily;
mod tools;
mod voice;

const PROBE_ORIGIN: &str = "http://127.0.0.1:18480";

/// Launch each embedded provider witness with a private network and a
/// launch-time proxy, without mutating the test runner's process environment.
async fn run_isolated(module: &str, name: &str) -> bool {
    run_isolated_with(module, name, &[]).await
}

/// `run_isolated` with extra environment for the isolated child only.
async fn run_isolated_with(module: &str, name: &str, env: &[(&str, &std::ffi::OsStr)]) -> bool {
    let namespace = std::fs::read_link("/proc/self/ns/net").unwrap();
    if let Some(parent) = std::env::var_os("ECHO_PINNED_MEDIA_PARENT_NETNS") {
        assert_ne!(namespace.as_os_str(), parent);
        return false;
    }
    let (_, module) = module.split_once("::").unwrap();
    let mut probe = Command::new("unshare");
    probe.args([
        "--user",
        "--map-root-user",
        "--net",
        "sh",
        "-c",
        "ip link set lo up && exec \"$@\"",
        "pinned-media",
    ]);
    probe
        .arg(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg(format!("{module}::{name}"))
        .arg("--nocapture");
    probe
        .env("ECHO_PINNED_MEDIA_PARENT_NETNS", namespace)
        .env("ECHO_PINNED_MEDIA_PORT", "18480")
        .env("RUST_MIN_STACK", "16777216")
        .envs(env.iter().copied())
        .kill_on_drop(true);
    voice::configure_provider_environment(&mut probe, PROBE_ORIGIN);
    let result = probe.output().await.unwrap();
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(
        result.status.success() && stdout.contains("test result: ok. 1 passed;"),
        "{name}: isolated embedded probe {stdout}\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    true
}

#[tokio::test]
async fn t3_pinned_codex_media_and_role_aware_transcripts() {
    if run_isolated(module_path!(), "t3_pinned_codex_media_and_role_aware_transcripts").await {
        return;
    }
    tokio::time::timeout(Duration::from_secs(25), Box::pin(journey()))
        .await
        .unwrap();
}

fn pinned_config(root: &Path) -> CodexConfig {
    CodexConfig {
        home: Some(root.join("home")),
        ..CodexConfig::default()
    }
}

async fn start_provider() -> (Child, ChildStdin, Lines<BufReader<ChildStdout>>, LocalRoutes) {
    let mut provider = Command::new("python3")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pinned_media/provider.py"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let input = provider.stdin.take().unwrap();
    let mut output = BufReader::new(provider.stdout.take().unwrap()).lines();
    let ready: Value = serde_json::from_str(&output.next_line().await.unwrap().unwrap()).unwrap();
    let origin = ready["origin"].as_str().unwrap();
    let routes = LocalRoutes::new(origin, origin).unwrap();
    (provider, input, output, routes)
}

async fn journey() {
    let directory = tempfile::tempdir().unwrap();
    let config = pinned_config(directory.path());
    let (mut provider, mut input, mut output, routes) = start_provider().await;
    let (commands, receive) = mpsc::channel(2);
    let remote = remote(&mut input, &mut output, receive);
    let client = client(&config, &routes, commands);
    let ((), (mut remote, echoed)) = tokio::join!(client, remote);
    remote.close();
    assert!((4..=8).contains(&echoed), "remote echoed {echoed} packets");
    input.write_all(b"{\"snapshot\":true}\n").await.unwrap();
    let observed: Value = serde_json::from_str(&output.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(
        observed,
        json!({"calls":[{
        "path":"/backend-api/codex/realtime/calls?intent=quicksilver&architecture=avas",
        "model":"gpt-live-1.1-codex", "alpha":"quicksilver=v2"}], "sidebands":1,"external":0})
    );
    call_session(&mut input, &mut output).await;
    drop(input);
    assert!(provider.wait().await.unwrap().success());
    drop(voice::api_home(&config).unwrap());
}

/// What the pinned server put in the call session it sent the provider.
async fn call_session(input: &mut ChildStdin, output: &mut Lines<BufReader<ChildStdout>>) {
    let mut ask = async |command: &str| -> Value {
        input.write_all(format!("{command}\n").as_bytes()).await.unwrap();
        serde_json::from_str(&output.next_line().await.unwrap().unwrap()).unwrap()
    };
    // The bridge sends no voice (owner, 2026-12-04): the account's voice
    // applies. Which voice, if any, the pinned server names in the session it
    // sends the provider is its own choice and changes across releases.
    let voices = ask(r#"{"call_voices":true}"#).await;
    assert_eq!(voices["call_voices"].as_array().map(Vec::len), Some(1), "{voices}");
    // The pinned server must hand the provider the Live prompt both as session
    // instructions and as the developer item that opens the Live history.
    assert_eq!(
        ask(r#"{"session":true}"#).await,
        json!({"session":{"instructions":"Live voice prompt", "initial_items":[{"type":"message",
            "role":"developer", "content":[{"type":"input_text","text":"Live voice prompt"}]}]}})
    );
    // Owned by Codex/OpenAI, not the bridge: the V3 call session Codex sends
    // for the bridge's start sets no turn detection, interruption or input
    // audio. Barge-in is the model's own judgment; a release that configures
    // it changes what the bridge's local cut sits on (ADR 0024, 2026-11-21).
    // `audio.output` held only the voice: 0.173 sends it with its default
    // voice, 0.174 and later leave the voice to the account and omit it.
    let observed = ask(r#"{"turn_taking":true}"#).await;
    assert_eq!(observed["turn_taking"]["paths"], json!([]), "{observed}");
    let audio = observed["turn_taking"]["audio"].as_array().unwrap();
    assert!(audio.iter().all(|key| key == "output"), "{observed}");
}

fn host_options<'a>(config: &'a CodexConfig, routes: &'a LocalRoutes, key: &'a Secret<String>) -> HostOptions<'a> {
    HostOptions {
        credential_source: None,
        config,
        mode: LiveMode::ApiKey,
        api_key: Some(key),
        routes: Some(routes),
        deadline: Instant::now() + Duration::from_secs(10),
        launch: None,
    }
}

async fn client(config: &CodexConfig, routes: &LocalRoutes, commands: mpsc::Sender<bool>) {
    let key = Secret::new("dummy-local-only".to_owned());
    let result = with_host_options(host_options(config, routes, &key), std::future::pending(), async |io| {
        let peer = Peer::create(PeerConfig {
            interface_allowlist: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            allow_loopback: true,
            queue_capacity: NonZeroUsize::new(32).unwrap(),
            ..PeerConfig::default()
        })
        .await
        .unwrap();
        let mut call = MediaCall::new(io, peer);
        call.start(
            &Options {
                instructions: "Client audio bridge",
                prompt: "Live voice prompt",
                model: None,
                effort: None,
                speed: echo_config::DelegateSpeed::Standard,
                time_zone: None,
                wake_time: echo_bridge::bridge_time::now,
                web_search: echo_config::WebSearch::default(),
                exec_cwd: None,
                connections: None,
            },
            vec![],
            Instant::now() + Duration::from_secs(10),
        )
        .await?;
        audio_round_trip(&mut call).await;
        commands.send(true).await.unwrap();
        transcripts(&mut call).await;
        commands.send(false).await.unwrap();
        commands.closed().await;
        call.close(Instant::now() + Duration::from_secs(3)).await?;
        Ok(())
    })
    .await;
    assert_eq!(result, Ok(()));
}

async fn transcripts<R: tokio::io::AsyncRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    call: &mut MediaCall<'_, R, W>,
) {
    let mut transcript = vec![];
    loop {
        match call.next().await.unwrap().into_parts().0 {
            Some(Event::Transcript { role, text, done }) => transcript.push(json!([role, text, done])),
            Some(Event::ReplyDone { text }) => {
                transcript.push(json!(["assistant", text, true]));
                break;
            }
            Some(Event::Other) | None => (),
            Some(
                Event::Closed
                | Event::Tool { .. }
                | Event::TurnStarted { .. }
                | Event::TurnCompleted { .. }
                | Event::ReplyHandoff(_)
                | Event::SpeechStarted
                | Event::SpeechStopped
                | Event::Session(_)
                | Event::ConnectLogin { .. }
                | Event::ConnectionReply(_),
            ) => {
                transcript.push(json!(["unexpected pinned-server event"]));
                break;
            }
        }
    }
    assert_eq!(
        transcript,
        vec![
            json!(["user", "ping", false]),
            json!(["user", "ping", true]),
            json!(["assistant", "echo-ok", false]),
            json!(["assistant", "echo-ok", true])
        ]
    );
}

async fn remote(
    input: &mut tokio::process::ChildStdin,
    output: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    mut commands: mpsc::Receiver<bool>,
) -> (LivePeer, usize) {
    let request: Value = serde_json::from_str(&output.next_line().await.unwrap().unwrap()).unwrap();
    let mut peer = LivePeer::bind(([127, 0, 0, 1], 0).into(), Instant::now().into_std())
        .await
        .unwrap();
    let answer = peer.answer(request["offer"].as_str().unwrap()).await.unwrap();
    input
        .write_all(format!("{}\n", json!({"answer":answer})).as_bytes())
        .await
        .unwrap();
    let mut echoed = 0;
    loop {
        echoed += echo_ready(&mut peer).await;
        tokio::select! {
            () = step(&mut peer) => (),
            observation = output.next_line() => {
                assert_eq!(observation.unwrap(), None, "provider rejected the pinned request");
                return (peer, echoed);
            },
            command = commands.recv() => match command {
                Some(true) => input.write_all(b"{\"transcripts\":true}\n").await.unwrap(),
                command => {
                    assert_eq!(command, Some(false), "client ended without media cleanup");
                    return (peer, echoed);
                },
            },
        }
    }
}

async fn echo_ready(peer: &mut LivePeer) -> usize {
    let mut echoed = 0;
    if peer.ready() {
        while let Some(frame) = peer.pop_audio() {
            peer.send_audio(frame, Instant::now().into_std()).await.unwrap();
            echoed += 1;
        }
    }
    echoed
}

/// The runner's `show_emotion`, offered after the session tools while the bridge serves the screen.
fn show_emotion_tool() -> Value {
    json!({"name":"show_emotion",
        "description":"Make a face on the Echo's screen for a moment, then the face returns. Use it sparingly, when the tone calls for it, and never instead of an answer.",
        "inputSchema":{"type":"object","properties":{
            "name":{"type":"string","description":"An emote's name. Built in: happy, sad, angry, surprised, laughing, love, confused, sleepy, wink, thinking, wave, nod, shake_head, thumbs_up, one, two, three, four, five, six, seven, eight, nine, ten, rock, paper, scissors, middle_finger. list_emotes also lists those saved on this Echo."},
            "duration_ms":{"type":"integer","minimum":500,"maximum":8000,
                "description":"Milliseconds the face shows, 500 to 8000; default 4000."},
            "steps":{"type":"array","minItems":2,"maxItems":12,
                "description":"Instead of name: faces shown one after another, such as counting on her fingers or a short routine. Pick the emote for each step and how long it shows, 500 to 8000 ms; up to 20000 ms in all; a longer sequence still plays, each step shortened to fit. A later call stops the rest.",
                "items":{"type":"object","properties":{
                        "name":{"type":"string","description":"An emote's name, as for name."},
                        "duration_ms":{"type":"integer","minimum":500,"maximum":8000}},
                    "required":["name","duration_ms"],"additionalProperties":false}}},
            "additionalProperties":false}})
}

/// The runner's emote library and media tools, after `show_emotion`.
fn emote_and_media_tools() -> [Value; 7] {
    [
        json!({"name":"list_emotes","description":"List the emotes show_emotion can play, with what each looks like, and the rules a saved emote follows. `drawable` says whether the screen plays library emotes now; `clips` are the active pack's own faces.","inputSchema":{"type":"object","properties":{},"additionalProperties":false}}),
        json!({"name":"get_emote","description":"Read an emote's definition, to change it. Version 0 is a built-in's own.","inputSchema":{"type":"object","properties":{"name":{"type":"string","description":"The emote's name, as list_emotes gives it."},"version":{"type":"integer","description":"Default: the current version."}},"required":["name"],"additionalProperties":false}}),
        json!({"name":"save_emote","description":"Save an emote, a short movement of the screen character that show_emotion plays, as its name's next version; a built-in name overrides the built-in. Bones rotate [x, y, z] degrees from a T-pose with the arms straight out: head x > 0 nods down, y > 0 turns to her left, z > 0 tilts to her right shoulder; spine x > 0 leans forward; leftUpperArm z -70 and rightUpperArm z 70 put the arms at her sides; leftLowerArm y < 0 and rightLowerArm y > 0 bend the elbows. A keyframe with only t_ms returns to her own pose. list_emotes gives the rules; a refusal names the field and the reason.","inputSchema":{"type":"object","properties":{"emote":{"type":"object","description":"The definition: format, name, description, duration_ms, loop and keyframes.","properties":{}}},"required":["emote"],"additionalProperties":false}}),
        json!({"name":"remove_emote","description":"Remove a saved emote and all its versions. Removing a saved built-in name brings the built-in back.","inputSchema":{"type":"object","properties":{"name":{"type":"string","description":"The emote's name, as list_emotes gives it."}},"required":["name"],"additionalProperties":false}}),
        json!({"name":"play_audio","description":"Play a WAV or MP3 from a local path or HTTPS URL.","inputSchema":{"type":"object","properties":{"path":{"type":"string"},"url":{"type":"string"},"volume":{"type":"number"},"loop":{"type":"boolean"}},"oneOf":[{"type":"object","properties":{},"required":["path"]},{"type":"object","properties":{},"required":["url"]}],"additionalProperties":false}}),
        json!({"name":"stop_audio","description":"Stop one clip by ID, or all clips when no ID is supplied.","inputSchema":{"type":"object","properties":{"clip_id":{"type":"string"}},"additionalProperties":false}}),
        json!({"name":"upload_file","description":"Send a file from the configured media or workspace root to a presigned HTTPS upload URL.","inputSchema":{"type":"object","properties":{"path":{"type":"string"},"upload_url":{"type":"string"},"headers":{"type":"object","properties":{},"additionalProperties":{"type":"string"}},"field":{"type":"string"}},"required":["path","upload_url"],"additionalProperties":false}}),
    ]
}

mod startup;
