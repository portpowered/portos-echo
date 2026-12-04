use super::*;

/// The fork install's standalone app server, which configs written before B1 name.
const FORK_CODEX: &str = "binary = \"/data/local/echo-bridge/codex-app-server\"";

#[tokio::test]
#[ignore = "requires the prebuilt Linux echo-bridge transaction test executable"]
async fn t3_c1_install_native_transaction_remaps_saved_configs() -> Test {
    let executable = driver()?;
    let (root, mut options) = quickstart_fixture()?;
    seed_native_fork(&root, &executable, 1_363_148)?;
    let old = CONFIG.replacen("[codex]\n", &format!("[codex]\n{FORK_CODEX}\n"), 1);
    assert_ne!(old, CONFIG, "the example config has no [codex] table");
    // Old fork configs carry the codex binary forward; a config written after B1 has none.
    let configs = [
        ("bridge.toml", old.as_str()),
        ("last-good/current/bridge.toml", old.as_str()),
        ("snapshots/before/bridge.toml", CONFIG),
    ];
    let legacy = root.0.join(FORK).join("private");
    for (leaf, source) in configs {
        write(&legacy.join(leaf), source.as_bytes())?;
    }
    install(&root, &mut options).await?;
    for (leaf, source) in configs {
        let bytes = fs::read_to_string(root.0.join(A2).join("private").join(leaf))?;
        let config: toml::Table = bytes.parse()?;
        let binary = (source != CONFIG).then_some("/data/local/echo/bin/codex-app-server");
        let found = config["codex"].get("binary").and_then(toml::Value::as_str);
        assert_eq!(found, binary, "{leaf}: codex.binary");
        for (section, key, expected) in [
            ("live", "credential_file", "/data/local/echo/private/live.json"),
            ("codex", "home", "/data/local/echo/private/codex-home"),
            ("codex", "ca_file", "/data/local/echo/bin/cacert.pem"),
            ("mcp", "state_dir", "/data/local/echo/private/portos"),
            (
                "screen",
                "pairing_token_file",
                "/data/local/echo/private/screen-pairing.txt",
            ),
            ("audit", "log_dir", "/data/local/echo/private/audit"),
            ("home", "dir", "/data/local/echo/home"),
        ] {
            assert_eq!(config[section][key].as_str(), Some(expected), "{leaf}: {section}.{key}");
        }
        assert_eq!(fs::read(legacy.join(leaf))?, source.as_bytes());
    }
    report(
        "F07: live, last-good and snapshot installer paths migrated; old codex.binary remapped, \
         binary-less config migrated without one; all three source configurations unchanged",
    )
}
