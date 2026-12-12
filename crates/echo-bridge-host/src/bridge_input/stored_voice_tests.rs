//! Owner, 2026-12-04: the account's voice applies, so a saved voice is dropped.
//! The loader only warns and never writes; the settings host removes the
//! stored `codex.voice` once at boot, and the next boot neither warns nor writes.
use super::configured;
use crate::bridge_settings::SettingsHost;
use echo_screen_contract::settings_v1::PromptTextsV1;

#[test]
fn settings_overlay_stored_voice_starts_without_it_with_one_warning() {
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().join("agent-home");
    std::fs::create_dir(&home).unwrap();
    let path = directory.path().join("bridge.toml");
    let example = include_str!("../../../../examples/bridge.example.toml").replace("echo.example.invalid", "127.0.0.1");
    std::fs::write(&path, format!("{example}\n[home]\ndir='{}'\n", home.display())).unwrap();
    let settings = home.join("settings.toml");
    let stored = "[voice]\nsession_listen_seconds=42\n[codex]\nvoice='alloy'\n";
    std::fs::write(&settings, stored).unwrap();
    let boot = || {
        let loaded = configured(path.to_str().unwrap().into(), "unused-trace".into(), None, None)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.config.unwrap().voice.session_listen_seconds, 42);
        let warning = loaded.settings_warning;
        let before = std::fs::read_to_string(&settings).unwrap();
        let startup = *loaded.startup.unwrap();
        let prompts = PromptTextsV1 {
            voice: "Synthetic voice".into(),
            runner: "Synthetic runner".into(),
        };
        SettingsHost::open(startup.base, startup.overlay, prompts, Vec::new()).unwrap();
        (warning, before, std::fs::read_to_string(&settings).unwrap())
    };
    let (warning, loaded, booted) = boot();
    assert_eq!(
        warning.as_deref(),
        Some("settings.toml: ignored codex.voice; the ChatGPT account's voice applies")
    );
    assert_eq!(loaded, stored);
    let table = |text: &str| text.parse::<toml::Table>().unwrap();
    assert_eq!(table(&booted), table("[voice]\nsession_listen_seconds=42\n"));
    // The second boot is a no-op: no warning and the same bytes.
    assert_eq!(boot(), (None, booted.clone(), booted));
}
