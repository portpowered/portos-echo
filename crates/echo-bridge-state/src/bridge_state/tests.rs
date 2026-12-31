//! T1: layout keys, set rotation and the operator commands on a temporary private directory.
use super::{
    boot,
    command::parse,
    layout::{Item, Layout, chatgpt_shaped, lock_path},
    store_io,
};
use crate::Error;
use echo_config::BridgeConfig;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

const CHATGPT_AUTH: &[u8] = b"{\"auth_mode\":\"chatgpt\",\"tokens\":{\"access_token\":\"synthetic-unit-session\"}}\n";
const API_AUTH: &[u8] = b"{\"auth_mode\":\"api_key\",\"OPENAI_API_KEY\":\"synthetic-unit-key\"}\n";
const GRANT: &[u8] = b"{\"version\":1,\"grant\":{\"access_token\":\"synthetic-unit-grant\"}}\n";
const MCP_CREDENTIALS: &[u8] = b"{\"spoof\":{\"access_token\":\"synthetic-unit-mcp\"}}\n";
const TLS_CERT: &[u8] = b"synthetic unit certificate\n";
const TLS_KEY: &[u8] = b"synthetic unit key\n";

struct Install {
    _root: tempfile::TempDir,
    private: PathBuf,
    home: PathBuf,
}

impl Install {
    fn new(mode: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let private = root.path().join("private");
        let home = root.path().join("home");
        fs::create_dir_all(private.join("codex-home")).unwrap();
        fs::create_dir_all(private.join("portos")).unwrap();
        fs::create_dir_all(home.join("prompts")).unwrap();
        let config = format!(
            "[echo]\nhost='echo.example.invalid'\n[live]\nmode='{mode}'\ncredential_file='{p}/live.json'\n\
             [agent]\n[mcp]\nstate_dir='{p}/portos'\n[screen]\npairing_token_file='{p}/screen-pairing.txt'\n\
             [audit]\nlog_dir='{p}/logs'\n[codex]\nhome='{p}/codex-home'\n[home]\ndir='{h}'\n",
            p = private.display(),
            h = home.display()
        );
        fs::write(private.join("bridge.toml"), config).unwrap();
        fs::write(private.join("launch.sh"), "#!/bin/sh\n").unwrap();
        fs::write(private.join("screen-pairing.txt"), "synthetic-unit-pair").unwrap();
        fs::write(private.join("codex-home/auth.json"), CHATGPT_AUTH).unwrap();
        fs::write(private.join("codex-home/installation_id"), "synthetic-installation").unwrap();
        fs::write(private.join("portos/grant.json"), GRANT).unwrap();
        fs::write(private.join("live.json"), "synthetic-unit-live").unwrap();
        fs::write(home.join("settings.toml"), "").unwrap();
        fs::write(home.join("prompts/voice.md"), "synthetic prompt\n").unwrap();
        Self {
            _root: root,
            private,
            home,
        }
    }

    fn config(&self) -> PathBuf {
        self.private.join("bridge.toml")
    }

    fn layout(&self) -> Layout {
        Layout::new(&self.config(), &BridgeConfig::load(self.config()).unwrap())
    }

    /// Where embedded Codex writes connection tokens: the `CODEX_HOME` the
    /// bridge sets for this config.
    fn codex_tokens(&self) -> PathBuf {
        let config = BridgeConfig::load(self.config()).unwrap();
        let vars = crate::codex_env::codex_env(&config.codex).unwrap();
        let (_, home) = vars.into_iter().find(|(key, _)| *key == "CODEX_HOME").unwrap();
        crate::bridge_state::credentials::file(Path::new(&home))
    }

    /// The token store and the TLS pair as a first connect leaves them, owner-only.
    fn connect(&self) {
        let credentials = self.codex_tokens();
        fs::write(&credentials, MCP_CREDENTIALS).unwrap();
        let tls = self.private.join("connect-tls");
        fs::create_dir_all(&tls).unwrap();
        fs::write(tls.join("cert.pem"), TLS_CERT).unwrap();
        fs::write(tls.join("key.pem"), TLS_KEY).unwrap();
        for file in [&credentials, &tls.join("cert.pem"), &tls.join("key.pem")] {
            fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
        }
        fs::set_permissions(&tls, fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn run(&self, words: &[&str]) -> Result<String, Error> {
        let mut args: Vec<String> = words.iter().map(ToString::to_string).collect();
        args.insert(1, "--config".into());
        args.insert(2, self.config().display().to_string());
        let mut out = Vec::new();
        parse(&args)?.execute(&mut out)?;
        Ok(String::from_utf8(out).unwrap())
    }
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

#[test]
fn layout_keys_follow_the_private_directory_and_the_mode() {
    let install = Install::new("api_key");
    let layout = install.layout();
    let keys: Vec<_> = layout
        .entries
        .iter()
        .map(|entry| (entry.item.name(), entry.key.as_str()))
        .collect();
    assert_eq!(
        keys,
        [
            ("config", "bridge.toml"),
            ("launch", "launch.sh"),
            ("screen_pairing", "screen-pairing.txt"),
            ("portos_grant", "portos"),
            ("chatgpt_auth", "codex-home/auth.json"),
            ("codex_installation", "codex-home/installation_id"),
            ("mcp_credentials", "codex-home/.credentials.json"),
            ("live_credential", "live.json"),
            ("settings", "home/settings.toml"),
            ("prompts", "home/prompts"),
            ("connect_tls", "connect-tls"),
            ("connection_keys", "connections"),
        ]
    );
    let chatgpt = Install::new("chatgpt");
    assert!(chatgpt.layout().entry(Item::LiveCredential).is_none());
    assert_eq!(layout.entry(Item::Prompts).unwrap().live, install.home.join("prompts"));
}

#[test]
fn only_chatgpt_shaped_credentials_are_restorable_as_chatgpt_auth() {
    assert!(chatgpt_shaped(CHATGPT_AUTH));
    assert!(!chatgpt_shaped(API_AUTH));
    assert!(!chatgpt_shaped(b"{\"OPENAI_API_KEY\":\"synthetic-unit-key\"}"));
    assert!(!chatgpt_shaped(b"not json"));
}

#[test]
fn publish_keeps_the_latest_set_and_two_dated_generations_owner_only() {
    let root = tempfile::tempdir().unwrap();
    let last_good = root.path().join("last-good");
    for second in 0..4u8 {
        let set = store_io::Set::from([("codex-home/auth.json".to_owned(), vec![second])]);
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        store_io::publish(&last_good, &set, now).unwrap();
    }
    assert_eq!(
        store_io::generations(&last_good).unwrap(),
        ["20231114T221320Z-1", "20231114T221320Z-2"]
    );
    assert_eq!(fs::read(last_good.join("current/codex-home/auth.json")).unwrap(), [3]);
    assert_eq!(
        fs::read(last_good.join("20231114T221320Z-2/codex-home/auth.json")).unwrap(),
        [2]
    );
    assert_eq!(mode(&last_good.join("current")), 0o700);
    assert_eq!(mode(&last_good.join("current/codex-home")), 0o700);
    assert_eq!(mode(&last_good.join("current/codex-home/auth.json")), 0o600);
    assert_eq!(store_io::display_time(UNIX_EPOCH), "1970-01-01T00:00:00Z");
    assert_eq!(
        store_io::stamp(UNIX_EPOCH + Duration::from_hours(264_384)),
        "20000229T000000Z"
    );
}

#[test]
fn snapshot_list_and_restore_round_trip_byte_identically() {
    let install = Install::new("api_key");
    let layout = install.layout();
    let ordinary = || {
        layout
            .entries
            .iter()
            .filter(|entry| entry.item != Item::PortosGrant)
            .map(|entry| store_io::read_live(entry).unwrap())
            .collect::<Vec<_>>()
    };
    let before = ordinary();
    assert_eq!(
        install.run(&["snapshot", "--tag", "before-trial"]).unwrap(),
        "snapshot before-trial: config,launch,screen_pairing,portos_grant,chatgpt_auth,codex_installation,\
         live_credential,settings,prompts\n"
    );
    assert_eq!(mode(&install.private.join("snapshots/before-trial")), 0o700);
    assert_eq!(mode(&install.private.join("snapshots/before-trial/live.json")), 0o600);
    let listed = install.run(&["list"]).unwrap();
    assert!(listed.starts_with("snapshot before-trial "), "{listed}");
    assert!(!listed.contains("synthetic"), "{listed}");

    fs::write(install.private.join("codex-home/auth.json"), API_AUTH).unwrap();
    fs::write(install.private.join("portos/grant.json"), b"{}").unwrap();
    fs::write(install.home.join("prompts/voice.md"), "changed\n").unwrap();
    fs::write(install.private.join("launch.sh"), "changed\n").unwrap();
    let restored = install.run(&["restore", "--tag", "before-trial"]).unwrap();
    assert!(
        restored.starts_with("portos_grant: skipped (freshness unverified)\nrestored: config launch "),
        "{restored}"
    );
    assert!(before == ordinary(), "restore was not byte-identical");
    assert_eq!(fs::read(install.private.join("portos/grant.json")).unwrap(), b"{}");
    assert_eq!(mode(&install.private.join("launch.sh")), 0o700);
    assert_eq!(mode(&install.private.join("codex-home/auth.json")), 0o600);
    assert_eq!(
        install.run(&["snapshot", "--tag", "before-trial"]),
        Err(Error::State("state: tag exists"))
    );
}

#[test]
fn restore_refuses_while_a_bridge_holds_the_run_lock() {
    let install = Install::new("chatgpt");
    install.run(&["snapshot", "--tag", "held"]).unwrap();
    let lock = boot::run_lock(&install.private).unwrap();
    assert!(boot::held(&lock_path(&install.private)));
    fs::write(install.private.join("screen-pairing.txt"), "changed").unwrap();
    assert_eq!(
        install.run(&["restore", "--tag", "held"]),
        Err(Error::State("state: a bridge holds the run lock"))
    );
    assert_eq!(
        fs::read(install.private.join("screen-pairing.txt")).unwrap(),
        b"changed"
    );
    drop(lock);
    install.run(&["restore", "--tag", "held"]).unwrap();
    assert_eq!(
        fs::read(install.private.join("screen-pairing.txt")).unwrap(),
        b"synthetic-unit-pair"
    );
}

#[test]
fn coordinator_snapshot_restores_known_items_and_ignores_the_binary() {
    let install = Install::new("chatgpt");
    let tag = install.private.join("snapshots/20261123-signedin");
    for (name, bytes) in [
        ("bridge.toml", fs::read(install.config()).unwrap()),
        ("screen-pairing.txt", b"synthetic-coordinator-pair".to_vec()),
        ("codex-home/auth.json", CHATGPT_AUTH.to_vec()),
        ("home/prompts/voice.md", b"coordinator prompt\n".to_vec()),
        ("echo-bridge.bin", vec![0x7f, b'E', b'L', b'F']),
    ] {
        fs::create_dir_all(tag.join(name).parent().unwrap()).unwrap();
        fs::write(tag.join(name), bytes).unwrap();
    }
    fs::write(install.private.join("codex-home/auth.json"), API_AUTH).unwrap();
    let listed = install.run(&["list"]).unwrap();
    assert!(
        listed.contains("snapshot 20261123-signedin ")
            && listed.ends_with(" config,screen_pairing,chatgpt_auth,prompts\n"),
        "{listed}"
    );
    assert_eq!(
        install.run(&["restore", "--tag", "20261123-signedin"]).unwrap(),
        "restored: config screen_pairing chatgpt_auth prompts\n"
    );
    assert_eq!(
        fs::read(install.private.join("codex-home/auth.json")).unwrap(),
        CHATGPT_AUTH
    );
    assert!(!install.private.join("echo-bridge.bin").exists());
}

#[test]
fn an_api_key_file_is_never_restored_as_chatgpt_auth() {
    let install = Install::new("chatgpt");
    fs::write(install.private.join("codex-home/auth.json"), API_AUTH).unwrap();
    install.run(&["snapshot", "--tag", "api-shaped"]).unwrap();
    fs::write(install.private.join("codex-home/auth.json"), CHATGPT_AUTH).unwrap();
    let restored = install.run(&["restore", "--tag", "api-shaped"]).unwrap();
    assert!(!restored.contains("chatgpt_auth"), "{restored}");
    assert_eq!(
        fs::read(install.private.join("codex-home/auth.json")).unwrap(),
        CHATGPT_AUTH
    );
}

#[test]
fn state_arguments_are_checked_before_anything_is_read() {
    let config = ["--config", "private/bridge.toml"];
    for words in [
        vec!["snapshot"],
        vec!["snapshot", "--tag", "../escape"],
        vec!["snapshot", "--tag", ".hidden"],
        vec!["restore"],
        vec!["restore", "--tag", "a", "--last-good"],
        vec!["list", "--tag", "a"],
        vec!["list", "--last-good"],
        vec!["remove"],
    ] {
        let args: Vec<String> = words.iter().chain(config.iter()).map(ToString::to_string).collect();
        assert!(matches!(parse(&args), Err(Error::Input)), "{words:?}");
    }
    let args: Vec<String> = ["list"].iter().map(ToString::to_string).collect();
    assert!(matches!(parse(&args), Err(Error::Input)));
    let install = Install::new("chatgpt");
    assert_eq!(install.run(&["list"]).unwrap(), "no state sets\n");
    assert_eq!(
        install.run(&["restore", "--last-good"]),
        Err(Error::State("state: no such set"))
    );
}

#[test]
fn layout_lists_mcp_credentials_and_connect_tls() {
    let install = Install::new("chatgpt");
    let layout = install.layout();
    let credentials = layout.entry(Item::McpCredentials).unwrap();
    assert_eq!(credentials.key, "codex-home/.credentials.json");
    assert_eq!(credentials.live, install.private.join("codex-home/.credentials.json"));
    assert!(!Item::McpCredentials.directory());
    assert_eq!(Item::McpCredentials.live_mode(), 0o600);
    let tls = layout.entry(Item::ConnectTls).unwrap();
    assert_eq!(tls.key, "connect-tls");
    assert_eq!(tls.live, install.private.join("connect-tls"));
    assert!(Item::ConnectTls.directory());
    assert_eq!(Item::ConnectTls.live_mode(), 0o600);

    let mut config = BridgeConfig::load(install.config()).unwrap();
    config.codex.home = None;
    let without_home = Layout::new(&install.config(), &config);
    assert!(without_home.entry(Item::McpCredentials).is_none());
    assert!(without_home.entry(Item::ConnectTls).is_some());
}

#[test]
fn snapshot_and_restore_round_trip_connection_state() {
    let install = Install::new("chatgpt");
    install.connect();
    let snapshot = install.run(&["snapshot", "--tag", "connected"]).unwrap();
    assert!(
        snapshot.starts_with("snapshot connected: ")
            && snapshot.contains(",mcp_credentials,")
            && snapshot.ends_with(",connect_tls\n"),
        "{snapshot}"
    );
    let set = install.private.join("snapshots/connected");
    assert_eq!(mode(&set.join("codex-home/.credentials.json")), 0o600);
    assert_eq!(mode(&set.join("connect-tls")), 0o700);
    assert_eq!(mode(&set.join("connect-tls/key.pem")), 0o600);
    let listed = install.run(&["list"]).unwrap();
    assert!(!listed.contains("synthetic"), "{listed}");

    let credentials = install.private.join("codex-home/.credentials.json");
    let tls = install.private.join("connect-tls");
    fs::write(&credentials, b"{}").unwrap();
    fs::remove_dir_all(&tls).unwrap();
    let restored = install.run(&["restore", "--tag", "connected"]).unwrap();
    assert!(
        restored.contains(" mcp_credentials ") && restored.ends_with(" connect_tls\n"),
        "{restored}"
    );
    assert!(!restored.contains("synthetic"), "{restored}");
    assert!(
        fs::read(&credentials).unwrap() == MCP_CREDENTIALS,
        "token store differs"
    );
    assert!(
        fs::read(tls.join("cert.pem")).unwrap() == TLS_CERT,
        "certificate differs"
    );
    assert!(fs::read(tls.join("key.pem")).unwrap() == TLS_KEY, "key differs");
    assert_eq!(mode(&credentials), 0o600);
    assert_eq!(mode(&tls), 0o700);
    assert_eq!(mode(&tls.join("cert.pem")), 0o600);
    assert_eq!(mode(&tls.join("key.pem")), 0o600);
}

#[test]
fn snapshot_and_restore_round_trip_connection_keys() {
    let install = Install::new("chatgpt");
    let keys = install.private.join("connections");
    fs::create_dir_all(&keys).unwrap();
    fs::write(keys.join("docs.key"), "SYNTHETIC_VALUE\n").unwrap();
    let snapshot = install.run(&["snapshot", "--tag", "keyed"]).unwrap();
    assert!(snapshot.ends_with(",connection_keys\n"), "{snapshot}");
    fs::remove_dir_all(&keys).unwrap();
    let restored = install.run(&["restore", "--tag", "keyed"]).unwrap();
    assert!(!snapshot.contains("SYNTHETIC") && !restored.contains("SYNTHETIC"));
    assert_eq!(fs::read(keys.join("docs.key")).unwrap(), b"SYNTHETIC_VALUE\n");
    assert_eq!((mode(&keys), mode(&keys.join("docs.key"))), (0o700, 0o600));
}

/// Last-good backs connection tokens up from where Codex writes them, in both
/// live modes: API-key mode's app server home is a sibling, its tokens are not.
#[test]
fn last_good_backs_up_tokens_from_the_codex_home_env_in_both_modes() {
    for mode in ["chatgpt", "api_key"] {
        let install = Install::new(mode);
        install.connect();
        let tokens = install.codex_tokens();
        assert_eq!(tokens, install.private.join("codex-home/.credentials.json"));
        assert_eq!(install.layout().entry(Item::McpCredentials).unwrap().live, tokens);
        let snapshot = install.run(&["snapshot", "--tag", "connected"]).unwrap();
        assert!(snapshot.contains(",mcp_credentials,"), "{mode}: {snapshot}");
        let copy = install.private.join("snapshots/connected/codex-home/.credentials.json");
        assert!(
            fs::read(copy).unwrap() == MCP_CREDENTIALS,
            "{mode}: token store differs"
        );
    }
}

#[test]
fn missing_credentials_file_is_not_an_error() {
    let install = Install::new("chatgpt");
    let layout = install.layout();
    for item in [Item::McpCredentials, Item::ConnectTls] {
        assert!(store_io::read_live(layout.entry(item).unwrap()).unwrap().is_none());
    }
    let snapshot = install.run(&["snapshot", "--tag", "unconnected"]).unwrap();
    assert!(
        !snapshot.contains("mcp_credentials") && !snapshot.contains("connect_tls"),
        "{snapshot}"
    );
    let restored = install.run(&["restore", "--tag", "unconnected"]).unwrap();
    assert!(
        !restored.contains("mcp_credentials") && !restored.contains("connect_tls"),
        "{restored}"
    );
    assert!(!install.private.join("codex-home/.credentials.json").exists());
    assert!(!install.private.join("connect-tls").exists());
}
