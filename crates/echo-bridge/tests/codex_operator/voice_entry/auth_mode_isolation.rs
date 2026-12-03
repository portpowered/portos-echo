//! T3: restart the delivered bridge across the real embedded account stores.
use super::*;
use echo_codex::codex_supervisor::{HomeMode, ProcessError};
use echo_config::LiveMode;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};

const KEY: &str = "synthetic-nominated-key";
const KEY_FILE: &[u8] = b"synthetic-nominated-key\r\n";
const PRIVATE_HOME_ERROR: &str = "echo-bridge: codex.home: private ownership unavailable\n";

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn auth_mode_isolation_switches_homes_and_preserves_chatgpt_account() {
    let fixture = installation().await;
    let key_file = fixture.root().join("credential");
    fs::write(&key_file, KEY_FILE).unwrap();
    fs::set_permissions(&key_file, fs::Permissions::from_mode(0o600)).unwrap();
    let api_home = api_path(&fixture);
    assert!(!api_home.exists());

    set_mode(&fixture, "chatgpt", "api_key");
    start_and_stop(&fixture, HomeMode::ApiKey, "api_key").await;
    let stored: Value = serde_json::from_slice(&fs::read(api_home.join("auth.json")).unwrap()).unwrap();
    assert_eq!(stored["auth_mode"], "apikey");
    assert!(
        stored["OPENAI_API_KEY"] == KEY,
        "API login did not persist the nominated value"
    );
    assert_base_unchanged(&fixture);
    seed_non_auth(&api_home, "API");

    set_mode(&fixture, "api_key", "chatgpt");
    start_and_stop(&fixture, HomeMode::Chatgpt, "chatgpt").await;
    assert_base_unchanged(&fixture);
    assert_non_auth(&api_home, "API");
    assert!(!api_home.join("auth.json").exists());
    assert!(fs::read(key_file).unwrap() == KEY_FILE, "nominated key source changed");
    assert_key_absent(fixture.home());
    assert_key_absent(&api_home);
    writeln!(
        std::io::stdout().lock(),
        "auth mode switch: ready=1+1, relink=0, ChatGPT auth preserved, API auth copy removed"
    )
    .unwrap();
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn auth_mode_isolation_chatgpt_accepts_absent_api_home_and_absent_api_auth() {
    let fixture = installation().await;
    start_and_stop(&fixture, HomeMode::Chatgpt, "chatgpt").await;
    let api_home = api_path(&fixture);
    assert!(!api_home.exists());
    drop(fixture.lease(HomeMode::ApiKey).unwrap());
    seed_non_auth(&api_home, "API");
    start_and_stop(&fixture, HomeMode::Chatgpt, "chatgpt").await;
    assert_base_unchanged(&fixture);
    assert!(!api_home.join("auth.json").exists());
    assert_non_auth(&api_home, "API");
    assert!(!fixture.root().join("credential").exists());
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn auth_mode_isolation_refuses_unsafe_cleanup_then_recovers() {
    let fixture = installation().await;
    drop(fixture.lease(HomeMode::ApiKey).unwrap());
    let api_auth = api_path(&fixture).join("auth.json");
    let key_file = fixture.root().join("credential");
    fs::write(&key_file, KEY_FILE).unwrap();
    fs::create_dir(&api_auth).unwrap();
    fs::write(api_auth.join("sentinel"), "keep").unwrap();

    assert_start_refused(&fixture).await;
    assert_eq!(fs::read_to_string(api_auth.join("sentinel")).unwrap(), "keep");
    assert_base_unchanged(&fixture);

    fs::remove_file(api_auth.join("sentinel")).unwrap();
    fs::remove_dir(api_auth).unwrap();
    start_and_stop(&fixture, HomeMode::Chatgpt, "chatgpt").await;
    assert_base_unchanged(&fixture);
    assert!(fs::read(key_file).unwrap() == KEY_FILE, "nominated key source changed");
    writeln!(
        std::io::stdout().lock(),
        "unsafe cleanup: exit=2, ready=0, safe retry ready=1"
    )
    .unwrap();
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn auth_mode_isolation_preserves_nominated_key_when_it_aliases_api_auth() {
    let fixture = installation().await;
    let root = fixture.root();
    let api_home = api_path(&fixture);
    let api_auth = api_home.join("auth.json");
    drop(fixture.lease(HomeMode::ApiKey).unwrap());
    fs::write(&api_auth, KEY_FILE).unwrap();
    symlink(&api_auth, root.join("key-link")).unwrap();
    symlink(&api_home, root.join("directory-link")).unwrap();
    fs::hard_link(&api_auth, root.join("hard-link")).unwrap();

    let mut previous = "credential";
    for source in [
        "hard-link",
        "codex-home-api-key/auth.json",
        "key-link",
        "directory-link/auth.json",
    ] {
        replace_setting(&fixture, "credential_file", previous, source);
        for (before, mode) in [("chatgpt", "api_key"), ("api_key", "chatgpt")] {
            set_mode(&fixture, before, mode);
            fixture
                .invoke(&["status", "--config", "bridge.toml"], 2, "", PRIVATE_HOME_ERROR)
                .await;
            assert_start_refused(&fixture).await;
            assert!(
                fs::read(root.join(source)).unwrap() == KEY_FILE,
                "nominated key changed"
            );
            assert_base_unchanged(&fixture);
        }
        if source == "hard-link" {
            fs::remove_file(root.join(source)).unwrap();
        }
        previous = source;
    }
    replace_setting(&fixture, "credential_file", previous, "credential");
    fs::rename(&api_auth, root.join("credential")).unwrap();
    start_and_stop(&fixture, HomeMode::Chatgpt, "chatgpt").await;
    assert!(fs::read(root.join("credential")).unwrap() == KEY_FILE);
}

async fn assert_start_refused(fixture: &EmbeddedVoice) {
    let mut process = Process::spawn(&mut fixture.command());
    process.collect(2).await;
    process.assert_collected();
    assert_eq!(process.stderr().await, PRIVATE_HOME_ERROR);
    assert!(process.lines.next_line().await.unwrap().is_none());
    assert_no_dial(&fixture.satellite).await;
    let events = fixture.trace_events();
    assert!(
        !events
            .iter()
            .any(|event| event == "bridge.ready" || event == "auth.relink_required")
    );
    assert_eq!(fixture.refreshes(), 0);
}

pub(super) async fn installation() -> EmbeddedVoice {
    let fixture = EmbeddedVoice::new(LiveMode::Chatgpt).await;
    let path = fixture.root().join("bridge.toml");
    let text = fs::read_to_string(&path)
        .unwrap()
        .replace("session_max_seconds = 600", "session_max_seconds = 60");
    fs::write(path, text).unwrap();
    seed_non_auth(fixture.home(), "ChatGPT");
    fixture
}

pub(super) async fn ready(fixture: &EmbeddedVoice, process: &mut Process) -> tokio::net::TcpStream {
    let satellite = register(fixture.ready_socket(process).await).await;
    assert_eq!(process.line().await, r#"{"event":"bridge.ready"}"#);
    satellite
}

async fn start_and_stop(fixture: &EmbeddedVoice, home_mode: HomeMode, mode: &str) {
    let trace_path = fixture.root().join("trace");
    if trace_path.exists() {
        fs::remove_file(&trace_path).unwrap();
    }
    let mut process = Process::spawn(&mut fixture.command());
    let mut satellite = ready(fixture, &mut process).await;
    assert!(matches!(fixture.lease(home_mode), Err(ProcessError::PrivateHome)));
    process.finish(0).await;
    process.assert_collected();
    assert_eq!(process.stderr().await, "");
    assert!(process.lines.next_line().await.unwrap().is_none());
    tokio::time::timeout(OBSERVATION_TIMEOUT, satellite.read_to_end(&mut Vec::new()))
        .await
        .unwrap()
        .unwrap();
    assert_home_reopened(fixture, home_mode);
    let events = fixture.trace_events();
    assert_eq!(events.iter().filter(|event| **event == "bridge.ready").count(), 1);
    assert_eq!(
        events.iter().filter(|event| **event == "auth.relink_required").count(),
        0
    );
    assert_eq!(fixture.refreshes(), 0);
    assert!(!strings_contain_key(&fs::read(&trace_path).unwrap()));
    presentation_released(&trace_path, mode, true);
}

fn assert_home_reopened(fixture: &EmbeddedVoice, home_mode: HomeMode) {
    // Probing the base lease after ChatGPT shuts down must leave sibling auth
    // untouched so the caller can observe what the bridge itself removed.
    let probe_mode = if home_mode == HomeMode::Chatgpt {
        HomeMode::Single
    } else {
        home_mode
    };
    let home = fixture.lease(probe_mode).unwrap();
    let expected = if home_mode == HomeMode::ApiKey {
        api_path(fixture)
    } else {
        fixture.home().to_path_buf()
    };
    assert_eq!(home.path(), expected);
}

pub(super) async fn connect_satellite(listener: &TcpListener) -> tokio::net::TcpStream {
    let satellite = tokio::time::timeout(OBSERVATION_TIMEOUT, listener.accept())
        .await
        .unwrap()
        .unwrap()
        .0;
    register(satellite).await
}

async fn register(mut satellite: tokio::net::TcpStream) -> tokio::net::TcpStream {
    assert_eq!(
        fixture::registration(&mut satellite).await,
        json!({"hassmic_failsafe_seconds":65})
    );
    assert_eq!(bridge_short::read(&mut satellite).await.0["type"], "describe");
    bridge_short::send(&mut satellite, "info", json!({"satellite":{"name":"synthetic"}})).await;
    satellite
}

fn api_path(fixture: &EmbeddedVoice) -> PathBuf {
    fixture.root().join("codex-home-api-key")
}

fn set_mode(fixture: &EmbeddedVoice, previous: &str, next: &str) {
    replace_setting(fixture, "mode", previous, next);
}

fn replace_setting(fixture: &EmbeddedVoice, field: &str, previous: &str, next: &str) {
    let path = fixture.root().join("bridge.toml");
    let text = fs::read_to_string(&path).unwrap();
    let before = format!(r#"{field} = "{previous}""#);
    assert_eq!(text.matches(&before).count(), 1);
    fs::write(path, text.replace(&before, &format!(r#"{field} = "{next}""#))).unwrap();
}

fn assert_base_unchanged(fixture: &EmbeddedVoice) {
    // The sibling auth may be deliberately unsafe, so take the base lease alone.
    let lease = fixture.lease(HomeMode::Single).unwrap();
    assert_eq!(lease.path(), fixture.home());
    assert!(
        fs::read(lease.path().join("auth.json")).unwrap() == chatgpt_auth(false),
        "original ChatGPT auth changed"
    );
    assert_non_auth(lease.path(), "ChatGPT");
}

const NON_AUTH: [&str; 3] = ["work/fixture-work", "fixture-cache", "fixture-logs"];

fn seed_non_auth(home: &Path, mode: &str) {
    for path in NON_AUTH {
        fs::write(home.join(path), format!("{mode} {path}")).unwrap();
    }
}

fn assert_non_auth(home: &Path, mode: &str) {
    for path in NON_AUTH {
        assert_eq!(fs::read_to_string(home.join(path)).unwrap(), format!("{mode} {path}"));
    }
}

fn assert_key_absent(home: &Path) {
    for entry in fs::read_dir(home).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            assert_key_absent(&entry.path());
        } else {
            assert!(
                !strings_contain_key(&fs::read(entry.path()).unwrap()),
                "API key survived in app-server state"
            );
        }
    }
}

fn strings_contain_key(bytes: &[u8]) -> bool {
    bytes.windows(KEY.len()).any(|window| window == KEY.as_bytes())
}
