//! T3: paired Settings saves and replacement, then real Live and Responses requests.
use super::runner_skills::{acknowledge_cut, drive_peer, read_json, send_json, start_provider, tick_clock};
use super::*;
use std::{fs, os::unix::fs::PermissionsExt};
use tokio::process::{Child, ChildStdin, ChildStdout};

type Lines = tokio::io::Lines<BufReader<ChildStdout>>;
const SIM_EPOCH: &str = "1800000000";

#[tokio::test]
async fn t3_pinned_runner_fast_mode() {
    let cases = Box::pin(async { tokio::join!(exercise(true), exercise(false)) });
    let (on, off) = tokio::time::timeout(Duration::from_secs(25), cases).await.unwrap();
    let priority = observed_request(on, "priority".into());
    let standard = observed_request(off, Value::Null);
    assert_eq!(priority, standard);
    writeln!(
        std::io::stdout(),
        "Paired on/off: each saved pending, reloaded, then returned no-op. Responses receives priority only for Fast. Live prompts and offer shape match at the fixed epoch."
    )
    .unwrap();
}

async fn exercise(fast: bool) -> Value {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = configure(root, listener.local_addr().unwrap().port());
    let base = root.join("bridge.toml");
    let settings = root.join("agent-home/settings.toml");
    let original = configure_fast_mode(&base, &settings, fast);
    let (mut provider, mut input, mut output) = start_provider();
    let ready = read_json(&mut output).await;
    let origin = ready["origin"].as_str().unwrap();
    save_and_reload(root, &listener, &config, origin, fast).await;
    assert_persisted(&base, &settings, &original, fast);
    send_json(&mut input, json!({"delegate_speed":true})).await;
    assert_eq!(read_json(&mut output).await, json!({"initialized":"delegate-speed"}));
    let observed = Box::pin(pinned_call(
        root,
        &listener,
        &config,
        origin,
        fast,
        (&mut input, &mut output),
    ))
    .await;
    drop(input);
    assert!(provider.wait().await.unwrap().success());
    drop(api_home(&config).unwrap());
    observed
}

async fn save_and_reload(root: &Path, listener: &TcpListener, config: &CodexConfig, origin: &str, fast: bool) {
    // A Settings change that requires real exec is refused in fixed-clock mode.
    let mut bridge = run_bridge(root, origin, false);
    let mut output = BufReader::new(bridge.stdout.take().unwrap()).lines();
    let satellite = listener.accept().await.unwrap().0;
    let replacement = replace(root, listener, satellite, &mut output, config, fast).await;
    drop(bridge.stdin.take());
    assert_clean_exit(bridge).await;
    drop(replacement);
    assert_eq!(count(root, "settings.restart_prepared"), 1);
    assert_eq!(count(root, "bridge.ready"), 2);
}

fn assert_persisted(base: &Path, settings: &Path, original: &str, fast: bool) {
    assert_eq!(fs::read(base).unwrap(), original.as_bytes());
    assert_eq!(fs::metadata(settings).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(
        fs::read_to_string(settings).unwrap(),
        format!(
            "[codex]\ndelegate_speed = \"{}\"\n\n[voice]\nsession_listen_seconds = 4\n",
            speed(fast)
        )
    );
}

async fn pinned_call(
    root: &Path,
    listener: &TcpListener,
    config: &CodexConfig,
    origin: &str,
    fast: bool,
    (provider_input, provider_output): (&mut ChildStdin, &mut Lines),
) -> Value {
    let mut bridge = run_bridge(root, origin, true);
    let mut input = bridge.stdin.take().unwrap();
    let mut output = BufReader::new(bridge.stdout.take().unwrap()).lines();
    let mut satellite = listener.accept().await.unwrap().0;
    admit(&mut satellite, &mut output, config).await;
    assert_snapshot(
        &reqwest::Client::builder().no_proxy().build().unwrap(),
        &settings_url(root),
        fast,
    )
    .await;
    let (mut peer, offer) = connect_call(
        root,
        &mut satellite,
        (provider_input, provider_output),
        (&mut input, &mut output),
    )
    .await;
    let observed = tokio::select! {
        value = drive_peer(&mut peer, model_receipt(provider_input, provider_output)) => value,
        () = tick_clock(&mut input, &mut output) => unreachable!("the clock driver runs until the receipt"),
    };
    drop(input);
    acknowledge_cut(&mut satellite).await;
    assert_clean_exit(bridge).await;
    peer.close();
    assert_eq!(count(root, "call.service_tier_downgraded"), 0);
    json!({"provider":observed, "offer":normalized_sdp(&offer)})
}

async fn model_receipt(input: &mut ChildStdin, output: &mut Lines) -> Value {
    send_json(input, json!({"session":true})).await;
    let live = read_json(output).await;
    send_json(input, json!({"transcripts":true})).await;
    assert_eq!(read_json(output).await, json!({"append":"delegate-speed"}));
    send_json(input, json!({"snapshot":"delegate-speed"})).await;
    let request = read_json(output).await;
    assert_eq!(request["sidebands"], 1);
    assert_eq!(request["external"], 0);
    assert_eq!(request["appends"], json!(["delegate-speed"]));
    assert_eq!(request["models"].as_array().unwrap().len(), 1);
    json!({"runner":request["models"][0], "live":live["session"]})
}

async fn assert_clean_exit(bridge: Child) {
    let result = bridge.wait_with_output().await.unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
}

fn configure_fast_mode(base: &Path, settings: &Path, fast: bool) -> String {
    let home = settings.parent().unwrap();
    fs::create_dir(home).unwrap();
    let text = fs::read_to_string(base).unwrap();
    let text = format!(
        "{text}\ndelegate_model = 'gpt-6-sol'\ndelegate_effort = 'low'\ndelegate_fast = true\n\n[home]\ndir = '{}'\nagent_tools = false\n",
        home.display()
    );
    fs::write(base, &text).unwrap();
    let initial = if fast { "[codex]\ndelegate_fast = false\n\n" } else { "" };
    fs::write(settings, format!("{initial}[voice]\nsession_listen_seconds = 4\n")).unwrap();
    text
}

/// The wire and overlay tier for the paired case. The base and the initial
/// overlay keep the legacy `delegate_fast` boolean, which still loads.
const fn speed(fast: bool) -> &'static str {
    if fast { "fast" } else { "standard" }
}

fn run_bridge(root: &Path, origin: &str, fixed_clock: bool) -> Child {
    let mut command = configured_command(root, origin);
    if fixed_clock {
        command.args(["--sim-clock", "--sim-epoch", SIM_EPOCH]);
    }
    command.spawn().unwrap()
}

async fn replace(
    root: &Path,
    listener: &TcpListener,
    mut old: TcpStream,
    output: &mut Lines,
    config: &CodexConfig,
    fast: bool,
) -> TcpStream {
    admit(&mut old, output, config).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let before = settings_url(root);
    assert_snapshot(&client, &before, !fast).await;
    save(&client, &before, fast, true).await;
    assert_eq!(old.read_to_end(&mut vec![]).await.unwrap(), 0);
    let mut active = listener.accept().await.unwrap().0;
    admit(&mut active, output, config).await;
    let after = settings_url(root);
    assert_snapshot(&client, &after, fast).await;
    save(&client, &after, fast, false).await;
    active
}

fn settings_url(root: &Path) -> reqwest::Url {
    let address = lifecycle::screen_address(root);
    assert_eq!(address.ip(), Ipv4Addr::LOCALHOST);
    let mut url = reqwest::Url::parse("http://127.0.0.1/settings/v2?token=synthetic-screen-pair").unwrap();
    url.set_port(Some(address.port())).unwrap();
    url
}

async fn save(client: &reqwest::Client, url: &reqwest::Url, fast: bool, pending: bool) {
    let response = client
        .patch(url.clone())
        .json(&json!({"version":2,"settings":{"codex":{"delegate_speed":speed(fast)}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"version":2,"restart_pending":pending})
    );
}

async fn assert_snapshot(client: &reqwest::Client, url: &reqwest::Url, fast: bool) {
    let response = client.get(url.clone()).send().await.unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let data: Value = response.json().await.unwrap();
    assert_eq!(data["settings"]["codex"]["delegate_speed"], speed(fast));
    assert_eq!(data["settings"]["voice"]["session_listen_seconds"], 4);
    assert_eq!(data["restart_pending"], false);
}

async fn connect_call(
    root: &Path,
    satellite: &mut TcpStream,
    (provider_input, provider_output): (&mut ChildStdin, &mut Lines),
    (clock_input, clock_output): (&mut ChildStdin, &mut Lines),
) -> (LivePeer, String) {
    let mut screen = lifecycle::screen(root).await;
    wake(satellite).await;
    let request: Value = serde_json::from_str(&provider_output.next_line().await.unwrap().unwrap()).unwrap();
    let mut peer = LivePeer::bind(([127, 0, 0, 1], 0).into(), Instant::now().into_std())
        .await
        .unwrap();
    let offer = request["offer"].as_str().unwrap().to_owned();
    let answer = peer.answer(&offer).await.unwrap();
    provider_input
        .write_all(format!("{}\n", json!({"answer":answer})).as_bytes())
        .await
        .unwrap();
    let connected =
        async { while lifecycle::next_frame(&mut screen).await.unwrap()["state"]["state"] != "connected" {} };
    tokio::pin!(connected);
    loop {
        tokio::select! {
            () = &mut connected => break,
            () = paced_step(&mut peer) => advance(clock_input, clock_output).await,
        }
    }
    (peer, offer)
}

fn observed_request(mut observed: Value, tier: Value) -> Value {
    let runner = observed["provider"]["runner"].as_object_mut().unwrap();
    assert_eq!(runner.remove("service_tier"), Some(tier));
    assert_eq!(runner["model"], "gpt-6-sol");
    assert_eq!(runner["reasoning"]["effort"], "low");
    let context = "[Call-start context: 2027-01-15 Friday 08:00:00 UTC+00:00; local offset unavailable]"; // lint-rules: allow-literal UTC calendar expectation, never an endpoint
    // The served screen's faces guidance follows the runner's call-start context.
    let prompt = runner["runner_prompt"].as_str().unwrap();
    assert!(prompt.contains(&format!("\n{context}\n\n")), "{prompt}");
    assert_eq!(prompt.lines().last(), Some(echo_config::RUNNER_EMOTION_GUIDANCE));
    let live = &observed["provider"]["live"];
    assert_eq!(live["instructions"].as_str().unwrap().lines().last(), Some(context));
    assert_eq!(
        live["initial_items"],
        json!([{"type":"message","role":"developer","content":[{"type":"input_text","text":live["instructions"]}]}])
    );
    observed
}

fn normalized_sdp(offer: &str) -> String {
    loopback_offer(offer);
    assert!(offer.lines().any(|line| line.starts_with("m=audio ")));
    assert!(offer.lines().any(|line| line.starts_with("m=application ")));
    let ssrc = offer
        .lines()
        .find_map(|line| line.strip_prefix("a=ssrc:")?.split_once(' ').map(|(id, _)| id))
        .unwrap();
    assert!(ssrc.parse::<u32>().is_ok());
    let track = format!("audio-{ssrc}");
    offer
        .lines()
        .map(|line| normalize_sdp_line(line, ssrc, &track))
        .collect::<Vec<_>>()
        .join("\n")
}

fn normalize_sdp_line(line: &str, ssrc: &str, track: &str) -> String {
    if let Some(origin) = line.strip_prefix("o=") {
        let mut fields: Vec<_> = origin.split_whitespace().collect();
        assert!(fields[1].parse::<u64>().is_ok());
        assert!(fields[2].parse::<u64>().is_ok());
        fields[1] = "<session ID>";
        fields[2] = "<session version>";
        return format!("o={}", fields.join(" "));
    }
    let Some((key, value)) = line.split_once(':') else {
        return line.to_owned();
    };
    match key {
        "a=ice-ufrag" | "a=ice-pwd" => {
            assert_ne!(value, "");
            format!("{key}:<generated>")
        }
        "a=fingerprint" => {
            let (algorithm, fingerprint) = value.split_once(' ').unwrap();
            assert_ne!(fingerprint, "");
            format!("{key}:{algorithm} <generated>")
        }
        "a=candidate" => {
            let mut fields: Vec<_> = value.split_whitespace().collect();
            assert!(fields[5].parse::<u16>().unwrap() > 0);
            fields[5] = "<ephemeral port>";
            format!("{key}:{}", fields.join(" "))
        }
        "a=ssrc" => {
            let (id, attributes) = value.split_once(' ').unwrap();
            assert_eq!(id, ssrc);
            let attributes = attributes.replace(track, "audio-<generated>");
            format!("{key}:<generated> {attributes}")
        }
        "a=msid" => {
            assert_eq!(value, format!("realtime {track}"));
            format!("{key}:realtime audio-<generated>")
        }
        _ => line.to_owned(),
    }
}
