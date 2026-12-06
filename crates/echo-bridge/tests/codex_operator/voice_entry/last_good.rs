//! T3: the delivered bridge keeps last-good boot state and starts from it when
//! the live config or `ChatGPT` credential breaks. Embedded Codex uses a loopback issuer.
use super::auth_mode_isolation::{installation, ready};
use super::*;
use echo_codex::codex_supervisor::HomeMode;
use std::fs;

const API_SHAPED: &[u8] = b"{\"auth_mode\":\"apikey\",\"OPENAI_API_KEY\":\"synthetic-overwrite-key\"}\n";
const ROTATED_REFRESH: &str = "synthetic-rotated-refresh";
const SECRETS: [&str; 5] = [
    "synthetic-refresh",
    "synthetic-overwrite-key",
    ROTATED_REFRESH,
    "synthetic-screen-pair",
    "synthetic-launch-line",
];
const RESTORED_CONFIG: &str = "echo-bridge: bridge.toml: started from the last-known-good copy\n";

/// Everything the bridge printed or traced, for the secret scan.
#[derive(Default)]
struct Recorded(String);

impl Recorded {
    fn add(&mut self, text: &str) {
        self.0.push_str(text);
    }

    fn assert_no_secret(&self) {
        for secret in SECRETS {
            assert!(!self.0.contains(secret), "a fake secret reached the output");
        }
        for expired in [false, true] {
            let auth: Value = serde_json::from_slice(&chatgpt_auth(expired)).unwrap();
            let access = auth["tokens"]["access_token"].as_str().unwrap();
            assert!(!self.0.contains(access), "a fake access token reached the output");
        }
    }
}

/// A `ChatGPT` installation with a launch script and, optionally, an agent home overlay.
async fn install(agent_home: bool) -> EmbeddedVoice {
    let fixture = installation().await;
    let root = fixture.root();
    fs::write(root.join("launch.sh"), "#!/bin/sh\n# synthetic-launch-line\n").unwrap();
    if !agent_home {
        return fixture;
    }
    let home = root.join("agent-home");
    fs::create_dir(&home).unwrap();
    fs::write(home.join("settings.toml"), "").unwrap();
    let base = root.join("bridge.toml");
    let text = format!(
        "{}\n[home]\ndir='{}'\n",
        fs::read_to_string(&base).unwrap(),
        home.display()
    );
    fs::write(base, text).unwrap();
    fixture
}

/// Start to `bridge.ready`, stop on EOF, and return the trace rows.
async fn cycle(fixture: &EmbeddedVoice, stderr: &str, recorded: &mut Recorded) -> Vec<Value> {
    let path = fixture.root().join("trace");
    let _ = fs::remove_file(&path);
    let mut process = Process::spawn(&mut fixture.command());
    let mut satellite = ready(fixture, &mut process).await;
    process.finish(0).await;
    process.assert_collected();
    let printed = process.stderr().await;
    recorded.add(&printed);
    assert_eq!(printed, stderr);
    assert!(process.lines.next_line().await.unwrap().is_none());
    tokio::time::timeout(OBSERVATION_TIMEOUT, satellite.read_to_end(&mut Vec::new()))
        .await
        .unwrap()
        .unwrap();
    drop(fixture.lease(HomeMode::Chatgpt).unwrap());
    recorded.add(&fs::read_to_string(&path).unwrap());
    trace(&path)
}

fn current(fixture: &EmbeddedVoice, key: &str) -> Vec<u8> {
    fs::read(fixture.root().join("last-good/current").join(key)).unwrap()
}

fn events<'a>(rows: &'a [Value], event: &str) -> Vec<&'a Value> {
    rows.iter().filter(|row| row["event"] == event).collect()
}

fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn last_good_copies_boot_state_after_ready_and_follows_a_token_rewrite() {
    let fixture = install(true).await;
    let root = fixture.root();
    let mut recorded = Recorded::default();
    let rows = cycle(&fixture, "", &mut recorded).await;
    assert_ready_snapshot(&fixture, &rows);

    // The app server rotates the token during the next admitted account read.
    fixture.replace_auth(Some(&chatgpt_auth(true)));
    let auth: Value = serde_json::from_slice(&chatgpt_auth(false)).unwrap();
    fixture.accept_refresh(json!({
        "id_token": auth["tokens"]["id_token"],
        "access_token": auth["tokens"]["access_token"],
        "refresh_token": ROTATED_REFRESH,
    }));
    let rows = cycle(&fixture, "", &mut recorded).await;
    let saved = events(&rows, "state.saved");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0]["trigger"], "admission");
    assert_eq!(saved[0]["items"], json!(["chatgpt_auth"]));
    assert_eq!(fixture.refreshes(), 1);
    let rotated = fs::read(fixture.home().join("auth.json")).unwrap();
    let auth: Value = serde_json::from_slice(&rotated).unwrap();
    assert!(
        auth["tokens"]["refresh_token"] == ROTATED_REFRESH,
        "refresh was not persisted"
    );
    assert!(
        current(&fixture, "codex-home/auth.json") == rotated,
        "copy did not follow the refresh"
    );
    let generations: Vec<_> = fs::read_dir(root.join("last-good"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| !path.ends_with("current"))
        .collect();
    assert_eq!(generations.len(), 1);
    assert!(fs::read(generations[0].join("codex-home/auth.json")).unwrap() == chatgpt_auth(false));
    recorded.assert_no_secret();
    writeln!(
        std::io::stdout().lock(),
        "last-good: ready saved 6 items; one refresh saved chatgpt_auth"
    )
    .unwrap();
}

fn assert_ready_snapshot(fixture: &EmbeddedVoice, rows: &[Value]) {
    let root = fixture.root();
    let saved = events(rows, "state.saved");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0]["trigger"], "ready");
    assert_eq!(
        saved[0]["items"],
        json!([
            "config",
            "launch",
            "screen_pairing",
            "chatgpt_auth",
            "codex_installation",
            "settings"
        ])
    );
    assert!(
        current(fixture, "codex-home/auth.json") == chatgpt_auth(false),
        "auth copy differs"
    );
    for (copy, live) in [
        ("bridge.toml", "bridge.toml"),
        ("launch.sh", "launch.sh"),
        ("credentials/screen-pairing.txt", "credentials/screen-pairing.txt"),
        ("codex-home/installation_id", "codex-home/installation_id"),
    ] {
        assert_eq!(current(fixture, copy), fs::read(root.join(live)).unwrap());
    }
    assert_eq!(current(fixture, "home/settings.toml"), b"");
    assert_eq!(mode(&root.join("last-good")), 0o700);
    assert_eq!(mode(&root.join("last-good/current/codex-home/auth.json")), 0o600);
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn last_good_config_restores_invalid_toml_at_startup() {
    let fixture = install(true).await;
    let root = fixture.root();
    let mut recorded = Recorded::default();
    cycle(&fixture, "", &mut recorded).await;
    let good = fs::read(root.join("bridge.toml")).unwrap();
    fs::write(root.join("bridge.toml"), "invalid [ toml\n").unwrap();
    let rows = cycle(&fixture, RESTORED_CONFIG, &mut recorded).await;
    let restored = events(&rows, "state.restored");
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0]["item"], "config");
    assert_eq!(events(&rows, "settings.ignored").len(), 1, "screen warning missing");
    assert_eq!(events(&rows, "bridge.ready").len(), 1);
    assert_eq!(fs::read(root.join("bridge.toml")).unwrap(), good);
    let rejected: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with("bridge.toml.rejected-"))
        .collect();
    assert_eq!(rejected.len(), 1);
    assert_eq!(fs::read(root.join(&rejected[0])).unwrap(), b"invalid [ toml\n");
    recorded.assert_no_secret();
    writeln!(
        std::io::stdout().lock(),
        "last-good: invalid config restored, rejected copy kept"
    )
    .unwrap();
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn last_good_auth_restores_after_an_api_key_overwrite_without_relink() {
    let fixture = install(true).await;
    let mut recorded = Recorded::default();
    cycle(&fixture, "", &mut recorded).await;
    fs::write(fixture.home().join("auth.json"), API_SHAPED).unwrap();
    let rows = cycle(&fixture, "", &mut recorded).await;
    let restored = events(&rows, "state.restored");
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0]["item"], "chatgpt_auth");
    assert_eq!(events(&rows, "state.restore_failed").len(), 0);
    assert_eq!(events(&rows, "auth.relink_required").len(), 0);
    assert_eq!(events(&rows, "bridge.ready").len(), 1);
    assert!(
        fs::read(fixture.home().join("auth.json")).unwrap() == chatgpt_auth(false),
        "auth not restored"
    );
    recorded.assert_no_secret();
    writeln!(
        std::io::stdout().lock(),
        "last-good: chatgpt_auth restored, ready=1, relink=0"
    )
    .unwrap();
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn last_good_stale_auth_fails_then_falls_through_to_relink() {
    let fixture = install(false).await;
    let root = fixture.root();
    let mut recorded = Recorded::default();
    cycle(&fixture, "", &mut recorded).await;
    let stale = chatgpt_auth(true);
    fs::write(root.join("last-good/current/codex-home/auth.json"), &stale).unwrap();
    fs::write(fixture.home().join("auth.json"), API_SHAPED).unwrap();
    let path = root.join("trace");
    fs::remove_file(&path).unwrap();
    let mut process = Process::spawn(&mut fixture.command());
    let rows = relinked(&path).await;
    process.finish(1).await;
    let printed = process.stderr().await;
    recorded.add(&printed);
    assert_eq!(printed, "echo-bridge: authorization\n");
    drop(fixture.lease(HomeMode::Chatgpt).unwrap());
    recorded.add(&fs::read_to_string(&path).unwrap());
    let position = |event: &str| rows.iter().position(|row| row["event"] == event).unwrap();
    let failed = &rows[position("state.restore_failed")];
    assert_eq!(failed["item"], "chatgpt_auth");
    assert_eq!(failed["reason"], "not_admitted");
    assert!(position("state.restore_failed") < position("auth.relink_required"));
    assert_eq!(events(&rows, "state.restored").len(), 0);
    assert_eq!(events(&rows, "bridge.ready").len(), 0);
    assert_eq!(fixture.refreshes(), 2);
    assert!(
        fs::read(fixture.home().join("auth.json")).unwrap() == API_SHAPED,
        "live file not put back"
    );
    assert!(current(&fixture, "codex-home/auth.json") == stale);
    recorded.assert_no_secret();
    writeln!(
        std::io::stdout().lock(),
        "last-good: stale copy restore_failed, then relink"
    )
    .unwrap();
}

/// Poll the trace until the relink row is written; partial lines are skipped.
async fn relinked(path: &Path) -> Vec<Value> {
    tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        loop {
            let rows: Vec<Value> = fs::read_to_string(path)
                .unwrap_or_default()
                .lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect();
            if rows.iter().any(|row| row["event"] == "auth.relink_required") {
                return rows;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    })
    .await
    .unwrap()
}

async fn state(fixture: &EmbeddedVoice, args: &[&str], recorded: &mut Recorded) -> (Option<i32>, String, String) {
    let mut words = vec!["state"];
    words.extend_from_slice(args);
    words.extend_from_slice(&["--config", "bridge.toml"]);
    let output = tokio::time::timeout(OBSERVATION_TIMEOUT, fixture.operator_command(&words).output())
        .await
        .unwrap()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    recorded.add(&stdout);
    recorded.add(&stderr);
    (output.status.code(), stdout, stderr)
}

/// A running bridge holds the run lock: restore refuses and changes nothing.
async fn refused_under_lock(fixture: &EmbeddedVoice, recorded: &mut Recorded) {
    let lock = fs::OpenOptions::new()
        .write(true)
        .open(fixture.root().join("bridge.run.lock"))
        .unwrap();
    lock.lock().unwrap();
    let (code, stdout, stderr) = state(fixture, &["restore", "--tag", "t3-before"], recorded).await;
    assert_eq!(
        (code, stdout.as_str(), stderr.as_str()),
        (Some(2), "", "echo-bridge: state: a bridge holds the run lock\n")
    );
    assert!(fs::read(fixture.home().join("auth.json")).unwrap() == API_SHAPED);
    drop(lock);
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn state_cli_snapshot_list_restore_round_trip_and_lock_refusal() {
    let fixture = install(true).await;
    let root = fixture.root();
    let mut recorded = Recorded::default();
    cycle(&fixture, "", &mut recorded).await;
    let items = "config,launch,screen_pairing,chatgpt_auth,codex_installation,settings";
    assert_ne!(fs::read(fixture.home().join("installation_id")).unwrap(), b"");
    let (code, stdout, _) = state(&fixture, &["snapshot", "--tag", "t3-before"], &mut recorded).await;
    assert_eq!((code, stdout), (Some(0), format!("snapshot t3-before: {items}\n")));
    let (code, stdout, _) = state(&fixture, &["list"], &mut recorded).await;
    assert_eq!(code, Some(0));
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines.len(), 2, "{stdout}");
    assert!(
        lines[0].starts_with("last-good current ")
            && lines[0].ends_with(" config,launch,screen_pairing,chatgpt_auth,codex_installation,settings")
    );
    assert!(lines[1].starts_with("snapshot t3-before ") && lines[1].ends_with(&format!(" {items}")));

    let originals: Vec<_> = [
        "bridge.toml",
        "launch.sh",
        "credentials/screen-pairing.txt",
        "codex-home/auth.json",
        "codex-home/installation_id",
    ]
    .iter()
    .map(|name| (*name, fs::read(root.join(name)).unwrap()))
    .collect();
    fs::write(fixture.home().join("auth.json"), API_SHAPED).unwrap();
    fs::write(fixture.home().join("installation_id"), "synthetic-changed-installation").unwrap();
    fs::write(root.join("credentials/screen-pairing.txt"), "changed").unwrap();
    fs::write(root.join("launch.sh"), "changed").unwrap();
    refused_under_lock(&fixture, &mut recorded).await;
    let (code, stdout, _) = state(&fixture, &["restore", "--tag", "t3-before"], &mut recorded).await;
    assert_eq!(
        (code, stdout),
        (Some(0), format!("restored: {}\n", items.replace(',', " ")))
    );
    for (name, bytes) in &originals {
        assert!(
            fs::read(root.join(name)).unwrap() == *bytes,
            "{name} not byte-identical"
        );
    }
    assert_eq!(mode(&root.join("launch.sh")), 0o700);
    let (code, stdout, _) = state(&fixture, &["restore", "--last-good"], &mut recorded).await;
    assert_eq!(
        (code, stdout.as_str()),
        (
            Some(0),
            "restored: config launch screen_pairing chatgpt_auth codex_installation settings\n"
        )
    );
    recorded.assert_no_secret();
    writeln!(
        std::io::stdout().lock(),
        "state cli: snapshot/list/restore byte-identical; locked restore exit=2"
    )
    .unwrap();
}
