//! T3: the delivered bridge keeps last-good boot state and starts from it when
//! the live config or `ChatGPT` credential breaks. Fake app server, loopback only.
use super::auth_mode_isolation::{CHATGPT_AUTH, await_ready, installation};
use super::*;
use std::fs;

const API_SHAPED: &[u8] = b"{\"auth_mode\":\"api_key\",\"OPENAI_API_KEY\":\"synthetic-overwrite-key\"}\n";
const ROTATED: &[u8] = b"{\"auth_mode\":\"chatgpt\",\"tokens\":{\"access_token\":\"synthetic-chat-session\"},\
\"last_refresh\":\"synthetic-rotated-refresh\"}\n";
const STALE: &[u8] = b"{\"auth_mode\":\"chatgpt\",\"tokens\":{\"access_token\":\"synthetic-stale-session\"}}\n";
const SECRETS: [&str; 6] = [
    "synthetic-chat-session",
    "synthetic-overwrite-key",
    "synthetic-rotated-refresh",
    "synthetic-stale-session",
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
    }
}

/// A `ChatGPT` installation with a launch script and, optionally, an agent home overlay.
async fn install(agent_home: bool) -> (Fixture, TcpListener) {
    let (fixture, listener) = installation().await;
    let root = fixture.directory.path();
    fs::write(root.join("launch.sh"), "#!/bin/sh\n# synthetic-launch-line\n").unwrap();
    if !agent_home {
        return (fixture, listener);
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
    (fixture, listener)
}

/// Start to `bridge.ready`, stop on EOF, and return the trace rows.
async fn cycle(fixture: &Fixture, listener: &TcpListener, stderr: &str, recorded: &mut Recorded) -> Vec<Value> {
    let path = fixture.directory.path().join("trace");
    let _ = fs::remove_file(&path);
    let mut process = Process::spawn(&mut command(fixture));
    let mut satellite = await_ready(listener, &mut process).await;
    process.finish(0).await;
    process.assert_collected();
    let printed = process.stderr().await;
    recorded.add(&printed);
    assert_eq!(printed, stderr);
    assert!(process.lines.next_line().await.unwrap().is_none());
    fixture.children_released().await;
    tokio::time::timeout(OBSERVATION_TIMEOUT, satellite.read_to_end(&mut Vec::new()))
        .await
        .unwrap()
        .unwrap();
    drop(fixture.owner());
    recorded.add(&fs::read_to_string(&path).unwrap());
    trace(&path)
}

fn current(fixture: &Fixture, key: &str) -> Vec<u8> {
    fs::read(fixture.directory.path().join("last-good/current").join(key)).unwrap()
}

fn events<'a>(rows: &'a [Value], event: &str) -> Vec<&'a Value> {
    rows.iter().filter(|row| row["event"] == event).collect()
}

fn launches(fixture: &Fixture) -> usize {
    fs::read_to_string(fixture.home.join("launches"))
        .unwrap()
        .lines()
        .count()
}

fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

#[tokio::test]
#[ignore = "T3 requires prebuilt echo-bridge and local Python"]
async fn last_good_copies_boot_state_after_ready_and_follows_a_token_rewrite() {
    let (fixture, listener) = install(true).await;
    let root = fixture.directory.path();
    let mut recorded = Recorded::default();
    let rows = cycle(&fixture, &listener, "", &mut recorded).await;
    let saved = events(&rows, "state.saved");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0]["trigger"], "ready");
    assert_eq!(
        saved[0]["items"],
        json!(["config", "launch", "screen_pairing", "chatgpt_auth", "settings"])
    );
    assert!(
        current(&fixture, "codex-home/auth.json") == CHATGPT_AUTH,
        "auth copy differs"
    );
    assert_eq!(
        current(&fixture, "bridge.toml"),
        fs::read(root.join("bridge.toml")).unwrap()
    );
    assert_eq!(
        current(&fixture, "launch.sh"),
        fs::read(root.join("launch.sh")).unwrap()
    );
    assert_eq!(
        current(&fixture, "screen-token"),
        fs::read(root.join("screen-token")).unwrap()
    );
    assert_eq!(current(&fixture, "home/settings.toml"), b"");
    assert_eq!(mode(&root.join("last-good")), 0o700);
    assert_eq!(mode(&root.join("last-good/current/codex-home/auth.json")), 0o600);

    // The app server rotates the token during the next admitted account read.
    fs::write(root.join("auth-rotate"), ROTATED).unwrap();
    let rows = cycle(&fixture, &listener, "", &mut recorded).await;
    let saved = events(&rows, "state.saved");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0]["trigger"], "admission");
    assert_eq!(saved[0]["items"], json!(["chatgpt_auth"]));
    assert!(
        fs::read(fixture.home.join("auth.json")).unwrap() == ROTATED,
        "fake rewrite missing"
    );
    assert!(
        current(&fixture, "codex-home/auth.json") == ROTATED,
        "copy did not follow the rewrite"
    );
    let generations: Vec<_> = fs::read_dir(root.join("last-good"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| !path.ends_with("current"))
        .collect();
    assert_eq!(generations.len(), 1);
    assert!(fs::read(generations[0].join("codex-home/auth.json")).unwrap() == CHATGPT_AUTH);
    recorded.assert_no_secret();
    writeln!(
        std::io::stdout().lock(),
        "last-good: ready saved 5 items; rewrite saved chatgpt_auth"
    )
    .unwrap();
}

#[tokio::test]
#[ignore = "T3 requires prebuilt echo-bridge and local Python"]
async fn last_good_config_restores_invalid_toml_at_startup() {
    let (fixture, listener) = install(true).await;
    let root = fixture.directory.path();
    let mut recorded = Recorded::default();
    cycle(&fixture, &listener, "", &mut recorded).await;
    let good = fs::read(root.join("bridge.toml")).unwrap();
    fs::write(root.join("bridge.toml"), "invalid [ toml\n").unwrap();
    let rows = cycle(&fixture, &listener, RESTORED_CONFIG, &mut recorded).await;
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
#[ignore = "T3 requires prebuilt echo-bridge and local Python"]
async fn last_good_auth_restores_after_an_api_key_overwrite_without_relink() {
    let (fixture, listener) = install(true).await;
    let mut recorded = Recorded::default();
    cycle(&fixture, &listener, "", &mut recorded).await;
    fs::write(fixture.home.join("auth.json"), API_SHAPED).unwrap();
    let started = launches(&fixture);
    let rows = cycle(&fixture, &listener, "", &mut recorded).await;
    assert_eq!(
        launches(&fixture) - started,
        2,
        "restore must retry admission exactly once"
    );
    let restored = events(&rows, "state.restored");
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0]["item"], "chatgpt_auth");
    assert_eq!(events(&rows, "state.restore_failed").len(), 0);
    assert_eq!(events(&rows, "auth.relink_required").len(), 0);
    assert_eq!(events(&rows, "bridge.ready").len(), 1);
    assert!(
        fs::read(fixture.home.join("auth.json")).unwrap() == CHATGPT_AUTH,
        "auth not restored"
    );
    recorded.assert_no_secret();
    writeln!(
        std::io::stdout().lock(),
        "last-good: chatgpt_auth restored, launches=2, relink=0"
    )
    .unwrap();
}

#[tokio::test]
#[ignore = "T3 requires prebuilt echo-bridge and local Python"]
async fn last_good_stale_auth_fails_then_falls_through_to_relink() {
    let (fixture, listener) = install(false).await;
    let root = fixture.directory.path();
    let mut recorded = Recorded::default();
    cycle(&fixture, &listener, "", &mut recorded).await;
    fs::write(root.join("last-good/current/codex-home/auth.json"), STALE).unwrap();
    fs::write(fixture.home.join("auth.json"), API_SHAPED).unwrap();
    let started = launches(&fixture);
    let path = root.join("trace");
    fs::remove_file(&path).unwrap();
    let mut process = Process::spawn(&mut command(&fixture));
    let rows = relinked(&path).await;
    process.finish(1).await;
    let printed = process.stderr().await;
    recorded.add(&printed);
    assert_eq!(printed, "echo-bridge: authorization\n");
    fixture.children_released().await;
    drop(fixture.owner());
    recorded.add(&fs::read_to_string(&path).unwrap());
    let position = |event: &str| rows.iter().position(|row| row["event"] == event).unwrap();
    let failed = &rows[position("state.restore_failed")];
    assert_eq!(failed["item"], "chatgpt_auth");
    assert_eq!(failed["reason"], "not_admitted");
    assert!(position("state.restore_failed") < position("auth.relink_required"));
    assert_eq!(events(&rows, "state.restored").len(), 0);
    assert_eq!(events(&rows, "bridge.ready").len(), 0);
    assert_eq!(launches(&fixture) - started, 2);
    assert!(
        fs::read(fixture.home.join("auth.json")).unwrap() == API_SHAPED,
        "live file not put back"
    );
    assert!(current(&fixture, "codex-home/auth.json") == STALE);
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

async fn state(fixture: &Fixture, args: &[&str], recorded: &mut Recorded) -> (Option<i32>, String, String) {
    let mut words = vec!["state"];
    words.extend_from_slice(args);
    words.extend_from_slice(&["--config", "bridge.toml"]);
    let output = tokio::time::timeout(
        OBSERVATION_TIMEOUT,
        bridge_wire_auth::command(fixture.directory.path(), &words).output(),
    )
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
async fn refused_under_lock(fixture: &Fixture, recorded: &mut Recorded) {
    let lock = fs::OpenOptions::new()
        .write(true)
        .open(fixture.directory.path().join("bridge.run.lock"))
        .unwrap();
    lock.lock().unwrap();
    let (code, stdout, stderr) = state(fixture, &["restore", "--tag", "t3-before"], recorded).await;
    assert_eq!(
        (code, stdout.as_str(), stderr.as_str()),
        (Some(2), "", "echo-bridge: state: a bridge holds the run lock\n")
    );
    assert!(fs::read(fixture.home.join("auth.json")).unwrap() == API_SHAPED);
    drop(lock);
}

#[tokio::test]
#[ignore = "T3 requires prebuilt echo-bridge and local Python"]
async fn state_cli_snapshot_list_restore_round_trip_and_lock_refusal() {
    let (fixture, listener) = install(true).await;
    let root = fixture.directory.path();
    let mut recorded = Recorded::default();
    cycle(&fixture, &listener, "", &mut recorded).await;
    let items = "config,launch,screen_pairing,chatgpt_auth,codex_installation,settings";
    fs::write(fixture.home.join("installation_id"), "synthetic-installation").unwrap();
    let (code, stdout, _) = state(&fixture, &["snapshot", "--tag", "t3-before"], &mut recorded).await;
    assert_eq!((code, stdout), (Some(0), format!("snapshot t3-before: {items}\n")));
    let (code, stdout, _) = state(&fixture, &["list"], &mut recorded).await;
    assert_eq!(code, Some(0));
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines.len(), 2, "{stdout}");
    assert!(
        lines[0].starts_with("last-good current ")
            && lines[0].ends_with(" config,launch,screen_pairing,chatgpt_auth,settings")
    );
    assert!(lines[1].starts_with("snapshot t3-before ") && lines[1].ends_with(&format!(" {items}")));

    let originals: Vec<_> = [
        "bridge.toml",
        "launch.sh",
        "screen-token",
        "home/auth.json",
        "home/installation_id",
    ]
    .iter()
    .map(|name| (*name, fs::read(root.join(name)).unwrap()))
    .collect();
    fs::write(fixture.home.join("auth.json"), API_SHAPED).unwrap();
    fs::write(root.join("screen-token"), "changed").unwrap();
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
            "restored: config launch screen_pairing chatgpt_auth settings\n"
        )
    );
    recorded.assert_no_secret();
    writeln!(
        std::io::stdout().lock(),
        "state cli: snapshot/list/restore byte-identical; locked restore exit=2"
    )
    .unwrap();
}
