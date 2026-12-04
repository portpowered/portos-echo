use super::{BridgeConfig, MINIMAL, SettingsOverlay, overlay};

#[test]
fn screen_settings_drop_daemon_era_muse_overlays() {
    let base = BridgeConfig::from_toml_str(&format!("{MINIMAL}\n[muse]\nstate_dir='/synthetic/muse'\n")).unwrap();
    assert!(base.muse.is_some());
    assert_eq!(SettingsOverlay::default().apply_to(&base).unwrap().muse, base.muse);
    // Daemon-era generations and clears load, change nothing and are not written back.
    for input in [
        "[muse]\nenabled=false",
        "[muse]\nurl='https://127.0.0.1:1'\nca_file='muse/connection-1/ca.der'\ncredential_file='muse/connection-1/credential'\n",
    ] {
        let legacy = overlay(input);
        assert_eq!(legacy.apply_to(&base).unwrap().muse, base.muse);
        assert_eq!(legacy.to_toml_string().unwrap(), "");
        assert_eq!(legacy, SettingsOverlay::default());
    }
    assert!(SettingsOverlay::from_toml_str("[muse]\nstate_dir='/synthetic/muse'").is_err());
}
