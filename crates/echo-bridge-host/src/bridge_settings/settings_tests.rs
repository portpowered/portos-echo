//! T1: the single persistence owner, real temporary files, no runtime or sockets.
use super::{settings_atomic::Stage, *};
use std::{fs, path::Path};

const BASE: &str = "[echo]\nhost='127.0.0.1'\n[live]\ncredential_file='absent/live'\n[agent]\n[mcp]\n[screen]\npairing_token_file='absent/pairing'\n[audit]\nlog_dir='absent/logs'\n";

fn setup() -> (tempfile::TempDir, SettingsStore) {
    let root = tempfile::tempdir().unwrap();
    let mut base = BridgeConfig::from_toml_str(BASE).unwrap();
    base.home = Some(echo_config::HomeConfig {
        dir: root.path().join("home"),
        agent_tools: echo_config::AgentTools::default(),
    });
    fs::write(root.path().join("bridge.toml"), BASE).unwrap();
    let store = SettingsStore::open(base, SettingsOverlay::default()).unwrap();
    (root, store)
}

fn patch(text: &str) -> SettingsOverlay {
    SettingsOverlay::from_toml_str(text).unwrap()
}

fn files(path: &Path) -> Vec<String> {
    let mut files: Vec<_> = fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    files
}

#[test]
fn screen_settings_store_sparse_saves_preserve_siblings_base_and_effective_values() {
    let (root, mut store) = setup();
    assert!(store.save(&patch("[agent]\ndaily_request_cap=4")).unwrap());
    assert_eq!(
        fs::read_to_string(store.home.join("settings.toml")).unwrap(),
        "[agent]\ndaily_request_cap = 4\n"
    );
    assert!(store.save(&patch("[codex]\nweb_search='cached'")).unwrap());
    let persisted = fs::read_to_string(store.home.join("settings.toml")).unwrap();
    assert_eq!(
        persisted,
        "[agent]\ndaily_request_cap = 4\n\n[codex]\nweb_search = \"cached\"\n"
    );
    let effective = patch(&persisted).apply_to(&store.base).unwrap();
    assert_eq!(effective, *store.effective());
    assert_eq!(effective.agent.daily_request_cap, 4);
    assert_eq!(effective.codex.web_search, echo_config::WebSearch::Cached);
    assert_eq!(effective.voice.session_listen_seconds, 15);
    assert_eq!(fs::read_to_string(root.path().join("bridge.toml")).unwrap(), BASE);
    assert_eq!(files(&store.home), ["settings.toml"]);
}

#[test]
fn screen_settings_store_invalid_candidate_does_not_write_or_change_accepted_state() {
    let (_root, mut store) = setup();
    store.save(&patch("[agent]\nmax_tool_calls=4")).unwrap();
    let path = store.home.join("settings.toml");
    let previous = fs::read(&path).unwrap();
    let config = store.effective().clone();
    for (input, expected) in [
        (
            "[agent]\nmax_tool_calls=33",
            "agent.max_tool_calls: must be within 1..=32",
        ),
        (
            "[voice]\nsession_listen_seconds=0",
            "voice.session_listen_seconds: must be within 3..=300",
        ),
    ] {
        assert_eq!(store.save(&patch(input)).unwrap_err().to_string(), expected);
        assert_eq!(fs::read(&path).unwrap(), previous);
        assert_eq!(store.effective(), &config);
        assert_eq!(files(&store.home), ["settings.toml"]);
    }
}

#[test]
fn screen_settings_store_noop_does_not_replace_or_request_restart() {
    let (_root, mut store) = setup();
    // Explicit server default and an absent voice have identical runtime meaning.
    assert!(!store.save(&patch("[codex]\nvoice='default'")).unwrap());
    assert!(!store.save(&patch("[agent]\nmax_tool_calls=4")).unwrap());
    assert_eq!(store.overlay.legacy_tool_cap(), Some(4));
    let before = fs::read(store.home.join("settings.toml")).unwrap();
    let duplicate = patch("[agent]\nmax_tool_calls=4");
    let mut stages = Vec::new();
    assert!(
        !store
            .save_with(&duplicate, |stage| {
                stages.push(stage);
                Ok(())
            })
            .unwrap()
    );
    assert_eq!(stages, []);
    assert_eq!(fs::read(store.home.join("settings.toml")).unwrap(), before);
    assert!(store.save(&patch("[voice]\nsession_listen_enabled=false")).unwrap());
    assert!(!store.effective().voice.session_listen_enabled);
}

#[test]
fn connections_change_needs_no_restart() {
    let (_root, mut store) = setup();
    assert!(store.save(&patch("[agent]\ndaily_request_cap=4")).unwrap());
    // A bridge that cannot restart still takes a connections-only change.
    store.restart_allowed = false;
    let effective = store.effective().clone();
    let add =
        patch("[[connections]]\nname='notion'\n\n[[connections]]\nname='spoof'\nurl='http://127.0.0.1:18080/mcp'\n");
    assert!(!store.save(&add).unwrap());
    assert_eq!(
        fs::read_to_string(store.home.join("settings.toml")).unwrap(),
        "[agent]\ndaily_request_cap = 4\n\n[[connections]]\nname = \"notion\"\n\n[[connections]]\nname = \"spoof\"\nurl = \"http://127.0.0.1:18080/mcp\"\n"
    );
    let names: Vec<_> = store.overlay.connections().iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["notion", "spoof"]);
    assert_eq!(store.effective(), &effective);
    assert_eq!(
        store.overlay.without_connections(),
        patch("[agent]\ndaily_request_cap=4")
    );
    let clear = SettingsOverlay::default().with_connections(Vec::new());
    assert!(!store.save(&clear).unwrap());
    assert_eq!(store.overlay.connections(), []);
    // A refused name writes nothing.
    let before = fs::read(store.home.join("settings.toml")).unwrap();
    let portos = SettingsOverlay::default().with_connections(vec![echo_config::SettingsConnection {
        name: "portos".into(),
        url: None,
        approval: None,
        ..Default::default()
    }]);
    let refused = store.save(&portos).unwrap_err().to_string();
    assert_eq!(refused, "connections.name: reserved for Port OS");
    assert_eq!(fs::read(store.home.join("settings.toml")).unwrap(), before);
    // Anything else still needs the restart this bridge cannot make.
    let cap = store.save(&patch("[agent]\ndaily_request_cap=5")).unwrap_err();
    assert!(matches!(cap, SettingsError::RestartUnavailable));
}

#[test]
fn screen_settings_store_pre_rename_failures_retain_file_mode_and_state_and_remove_temp() {
    let (_root, mut store) = setup();
    store.save(&patch("[agent]\ndaily_request_cap=4")).unwrap();
    let path = store.home.join("settings.toml");
    let previous = fs::read(&path).unwrap();
    for failed in [Stage::Create, Stage::Write, Stage::FileSync, Stage::Rename] {
        let error = store
            .save_with(&patch("[agent]\ndaily_request_cap=5"), |stage| {
                if stage == failed {
                    Err(std::io::Error::other("SYNTHETIC_VALUE"))
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
        assert_eq!(error.to_string(), "Could not save file; previous file retained");
        assert_eq!(fs::read(&path).unwrap(), previous);
        assert_eq!(store.effective().agent.daily_request_cap, 4);
        assert_eq!(files(&store.home), ["settings.toml"]);
        #[cfg(unix)]
        assert_eq!(mode(&path), 0o600);
    }
    assert!(store.save(&patch("[agent]\ndaily_request_cap=5")).unwrap());
}

#[test]
fn screen_settings_store_directory_sync_failure_reports_uncertainty_without_false_rollback() {
    let (_root, mut store) = setup();
    store.save(&patch("[agent]\ndaily_request_cap=4")).unwrap();
    let error = store
        .save_with(&patch("[agent]\ndaily_request_cap=5"), |stage| {
            if stage == Stage::DirectorySync {
                Err(std::io::Error::other("synthetic"))
            } else {
                Ok(())
            }
        })
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "File replaced but durability is uncertain; reload before saving again"
    );
    assert_eq!(
        fs::read_to_string(store.home.join("settings.toml")).unwrap(),
        "[agent]\ndaily_request_cap = 5\n"
    );
    assert_eq!(store.effective().agent.daily_request_cap, 4);
    assert_eq!(files(&store.home), ["settings.toml"]);
    assert!(matches!(
        store.save(&patch("[agent]\ndaily_request_cap=6")),
        Err(SettingsError::Durability)
    ));
}

#[test]
fn screen_settings_store_prompt_boundaries_preserve_exact_utf8_and_fixed_destinations() {
    let (_root, mut store) = setup();
    for kind in [PromptKind::Voice, PromptKind::Runner] {
        let path = store.home.join("prompts").join(kind.filename());
        for text in [
            "x".into(),
            "\u{8a9e}\n<script>inert text</script>\n".into(),
            "a".repeat(32_768),
        ] {
            store.save_prompt(kind, &text).unwrap();
            assert_eq!(fs::read(&path).unwrap(), text.as_bytes());
        }
        let before = fs::read(&path).unwrap();
        for text in [
            String::new(),
            " \n\t".into(),
            "a".repeat(32_769),
            "\u{8a9e}".repeat(10_923),
        ] {
            let error = store.save_prompt(kind, &text).unwrap_err();
            let reason = if text.trim().is_empty() {
                "empty prompt"
            } else {
                "prompt exceeds 32768 bytes"
            };
            assert_eq!(error.to_string(), format!("prompts/{}: {reason}", kind.filename()));
            assert_eq!(fs::read(&path).unwrap(), before);
        }
    }
    assert_eq!(files(&store.home.join("prompts")), ["runner.md", "voice.md"]);
    assert_eq!(files(&store.home), ["prompts"]);
    assert_eq!(store.effective().agent.daily_request_cap, 500);
}

#[test]
fn screen_settings_store_prompt_atomic_failures_preserve_previous_bytes_until_rename() {
    let (_root, mut store) = setup();
    store.save_prompt(PromptKind::Voice, "previous").unwrap();
    let directory = store.home.join("prompts");
    for failed in [
        Stage::Create,
        Stage::Write,
        Stage::FileSync,
        Stage::Rename,
        Stage::DirectorySync,
    ] {
        let error = settings_atomic::replace(&directory, "voice.md", b"replacement", |stage| {
            if stage == failed {
                Err(std::io::Error::other("synthetic"))
            } else {
                Ok(())
            }
        })
        .unwrap_err();
        let after_rename = failed == Stage::DirectorySync;
        assert_eq!(matches!(error, SettingsError::Durability), after_rename);
        assert_eq!(
            fs::read_to_string(directory.join("voice.md")).unwrap(),
            if after_rename { "replacement" } else { "previous" }
        );
        assert_eq!(files(&directory), ["voice.md"]);
    }
}

#[test]
fn screen_settings_store_real_rename_failure_cleans_temp_and_does_not_accept_save() {
    let (_root, mut store) = setup();
    let target = store.home.join("settings.toml");
    fs::create_dir(&target).unwrap();
    assert!(matches!(
        store.save(&patch("[agent]\ndaily_request_cap=4")),
        Err(SettingsError::Persistence)
    ));
    assert!(target.is_dir());
    assert_eq!(store.effective().agent.daily_request_cap, 500);
    assert_eq!(files(&store.home), ["settings.toml"]);
    store.save_prompt(PromptKind::Voice, "voice").unwrap();
    assert_eq!(
        fs::read_to_string(store.home.join("prompts/voice.md")).unwrap(),
        "voice"
    );
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

#[cfg(unix)]
#[test]
fn screen_settings_store_replacements_are_owner_only_and_do_not_follow_destination_symlinks() {
    use std::os::unix::{fs::PermissionsExt, fs::symlink};
    let (root, mut store) = setup();
    let other = root.path().join("untouched");
    fs::write(&other, "outside target").unwrap();
    let path = store.home.join("settings.toml");
    symlink(&other, &path).unwrap();
    assert!(store.save(&patch("[agent]\ndaily_request_cap=4")).unwrap());
    assert!(!fs::symlink_metadata(&path).unwrap().is_symlink());
    assert_eq!(fs::read_to_string(&other).unwrap(), "outside target");
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(&store.home), 0o700);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(store.save(&patch("[agent]\ndaily_request_cap=5")).unwrap());
    assert_eq!(mode(&path), 0o600);
    for kind in [PromptKind::Voice, PromptKind::Runner] {
        store.save_prompt(kind, "prompt").unwrap();
        assert_eq!(mode(&store.home.join("prompts").join(kind.filename())), 0o600);
    }
    assert_eq!(mode(&store.home.join("prompts")), 0o700);
}

#[test]
fn screen_settings_atomic_replace_refuses_a_missing_directory_without_creating_it() {
    let root = tempfile::tempdir().unwrap();
    let missing = root.path().join("missing");
    let result = settings_atomic::replace(&missing, "voice.md", b"x", |_| Ok(()));
    assert!(matches!(result, Err(SettingsError::Persistence)));
    assert!(!missing.exists());
    assert_eq!(files(root.path()), Vec::<String>::new());
}

#[test]
fn screen_settings_store_shared_owner_serializes_sparse_concurrent_saves() {
    let (_root, store) = setup();
    let shared = std::sync::Mutex::new(store);
    std::thread::scope(|scope| {
        for input in ["[agent]\ndaily_request_cap=4", "[codex]\nweb_search='cached'"] {
            let shared = &shared;
            scope.spawn(move || assert!(shared.lock().unwrap().save(&patch(input)).unwrap()));
        }
    });
    let store = shared.into_inner().unwrap();
    let persisted = fs::read_to_string(store.home.join("settings.toml")).unwrap();
    assert_eq!(patch(&persisted).apply_to(&store.base).unwrap(), *store.effective());
    assert_eq!(store.effective().agent.daily_request_cap, 4);
    assert_eq!(store.effective().codex.web_search, echo_config::WebSearch::Cached);
    assert_eq!(files(&store.home), ["settings.toml"]);
}

#[test]
fn screen_settings_store_requires_configured_home_and_validates_adopted_overlay() {
    let base = BridgeConfig::from_toml_str(BASE).unwrap();
    assert!(matches!(
        SettingsStore::open(base, SettingsOverlay::default()),
        Err(SettingsError::Unavailable)
    ));
    let (_root, store) = setup();
    let base = store.base;
    assert!(matches!(
        SettingsStore::open(base.clone(), patch("[agent]\nmax_tool_calls=33")),
        Err(SettingsError::Validation(_))
    ));
    let store = SettingsStore::open(base, patch("[agent]\nmax_tool_calls=4")).unwrap();
    assert_eq!(store.overlay.legacy_tool_cap(), Some(4));
    assert_eq!(files(&store.home), [] as [&str; 0]);
}

#[test]
fn screen_pack_store_persists_selection_without_voice_restart_and_preserves_siblings() {
    let (_root, mut store) = setup();
    assert!(store.save(&patch("[agent]\ndaily_request_cap=4")).unwrap());
    let before = store.effective().clone();
    for selection in ["template@0.1.0", "local-pack", ""] {
        let overlay = patch(&format!("screen_pack='{selection}'"));
        assert!(!store.save(&overlay).unwrap());
        assert_eq!(*store.effective(), before);
        let persisted = fs::read_to_string(store.home.join("settings.toml")).unwrap();
        let restored = patch(&persisted);
        assert_eq!(restored.screen_pack(), Some(selection));
        assert_eq!(restored.apply_to(&store.base).unwrap().agent.daily_request_cap, 4);
        assert!(!store.save(&overlay).unwrap());
        assert_eq!(fs::read_to_string(store.home.join("settings.toml")).unwrap(), persisted);
    }
    assert!(store.save(&patch("[voice]\nsession_listen_enabled=false")).unwrap());
    let restored = patch(&fs::read_to_string(store.home.join("settings.toml")).unwrap());
    assert_eq!(restored.screen_pack(), Some(""));
    assert!(!restored.apply_to(&store.base).unwrap().voice.session_listen_enabled);
    assert_eq!(files(&store.home), ["settings.toml"]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(store.home.join("settings.toml"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}

#[test]
fn screen_pack_store_failed_selection_save_retains_previous_file_and_accepted_choice() {
    let (_root, mut store) = setup();
    assert!(!store.save(&patch("screen_pack='template@0.1.0'")).unwrap());
    let before = fs::read(store.home.join("settings.toml")).unwrap();
    for stage in [Stage::Create, Stage::Write, Stage::FileSync, Stage::Rename] {
        let error = store.save_with(&patch("screen_pack=''"), |current| {
            if current == stage {
                Err(std::io::Error::other("synthetic persistence failure"))
            } else {
                Ok(())
            }
        });
        assert!(matches!(error, Err(SettingsError::Persistence)));
        assert_eq!(store.overlay.screen_pack(), Some("template@0.1.0"));
        assert_eq!(fs::read(store.home.join("settings.toml")).unwrap(), before);
        assert_eq!(files(&store.home), ["settings.toml"]);
    }
}

#[cfg(unix)]
#[test]
fn screen_pack_activation_confirms_its_own_replacement_after_sync_failure() {
    let (_root, mut store) = setup();
    store.save(&patch("screen_pack='default@0.3.0'")).unwrap();
    store.fail_next_directory_sync = true;
    assert!(!store.save_confirmed(&patch("screen_pack='companion@0.2.2'")).unwrap());
    assert_eq!(store.overlay.screen_pack(), Some("companion@0.2.2"));
    assert_eq!(
        fs::read_to_string(store.home.join("settings.toml")).unwrap(),
        "screen_pack = \"companion@0.2.2\"\n"
    );
    assert!(!store.uncertain);
    assert_eq!(files(&store.home), ["settings.toml"]);
}

/// Owner, 2026-12-04: boot removes a stored `codex.voice` once, keeps every
/// other key, drops an emptied `[codex]`, and leaves what the loader refuses.
#[test]
fn stored_voice_is_removed_once_and_every_other_key_stays() {
    let (root, mut store) = setup();
    let path = store.home.join("settings.toml");
    assert!(!store.drop_stored_voice().unwrap());
    let table = |text: &str| text.parse::<toml::Table>().unwrap();
    for (stored, kept) in [
        (
            "[voice]\nsession_listen_seconds=42\n[codex]\nvoice='alloy'\n",
            "[voice]\nsession_listen_seconds=42\n",
        ),
        (
            "codex.voice='alloy'\ncodex.delegate_model='synthetic'\n",
            "[codex]\ndelegate_model='synthetic'\n",
        ),
        (
            "codex = { voice = 'alloy' }\n[agent]\ndaily_request_cap=3\n",
            "[agent]\ndaily_request_cap=3\n",
        ),
    ] {
        fs::write(&path, stored).unwrap();
        assert!(store.drop_stored_voice().unwrap());
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(table(&text), table(kept));
        #[cfg(unix)]
        assert_eq!(mode(&path), 0o600);
        assert!(!store.drop_stored_voice().unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }
    fs::write(&path, "codex.voice = \n").unwrap();
    assert!(!store.drop_stored_voice().unwrap());
    assert_eq!(fs::read_to_string(&path).unwrap(), "codex.voice = \n");
    #[cfg(unix)]
    {
        let other = root.path().join("untouched");
        fs::write(&other, "codex.voice = 'alloy'\n").unwrap();
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&other, &path).unwrap();
        assert!(!store.drop_stored_voice().unwrap());
        assert_eq!(fs::read_to_string(&other).unwrap(), "codex.voice = 'alloy'\n");
    }
    let _ = root;
    assert!(!store.uncertain);
    assert_eq!(files(&store.home), ["settings.toml"]);
}
