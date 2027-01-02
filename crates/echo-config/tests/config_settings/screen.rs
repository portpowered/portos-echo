use super::{BridgeConfig, MINIMAL, overlay};
use echo_config::{CaptionReadings, SettingsOverlay, SettingsScreen};

#[test]
fn an_upgrade_from_the_device_clock_keeps_pack_and_endpoint_choices() {
    let current = "screen_pack='sample'\n[portos_endpoint]\nenabled=true\n[screen]\nclock=false";
    let legacy = overlay(&format!("{current}\ntime_zone='device'"));
    let expected = overlay(current);
    assert_eq!(legacy, expected);
    assert_eq!(legacy.to_toml_string().unwrap(), expected.to_toml_string().unwrap());
    for zone in ["'SYNTHETIC_VALUE'", "true"] {
        let error = SettingsOverlay::from_toml_str(&format!("{current}\ntime_zone={zone}")).unwrap_err();
        assert_eq!(error.to_string(), "screen.time_zone: invalid type or value");
    }
}

#[test]
fn screen_settings_captions_override_the_base_and_merge_sparsely() {
    let base = MINIMAL.replace("[screen]\n", "[screen]\ncaptions=false\ncaption_readings='off'\n");
    let base = BridgeConfig::from_toml_str(&base).unwrap();
    let other = overlay("[codex]\ndelegate_effort='low'");
    let inherited = other.apply_to(&base).unwrap();
    assert!(!inherited.screen.captions);
    assert_eq!(inherited.screen.caption_readings, CaptionReadings::Off);

    let captions = other.merge(&overlay("[screen]\ncaptions=true"));
    assert_eq!(
        captions.to_toml_string().unwrap(),
        "[codex]\ndelegate_effort = \"low\"\n\n[screen]\ncaptions = true\n"
    );
    let effective = captions.apply_to(&base).unwrap();
    assert!(effective.screen.captions);
    assert_eq!(effective.screen.caption_readings, CaptionReadings::Off);

    let both = captions.merge(&overlay("[screen]\ncaption_readings='auto'"));
    let encoded = both.to_toml_string().unwrap();
    assert_eq!(
        encoded,
        "[codex]\ndelegate_effort = \"low\"\n\n[screen]\ncaption_readings = \"auto\"\ncaptions = true\n"
    );
    let reloaded = overlay(&encoded);
    assert_eq!(reloaded, both);
    let effective = reloaded.apply_to(&base).unwrap();
    assert!(effective.screen.captions);
    assert_eq!(effective.screen.caption_readings, CaptionReadings::Auto);
    assert_eq!(effective.screen.pairing_token_file, base.screen.pairing_token_file);
    assert!(!base.screen.captions);
}

#[test]
fn screen_settings_caption_patch_builds_the_same_overlay_as_stored_text() {
    for (captions, readings, stored) in [
        (Some(false), None, "[screen]\ncaptions=false"),
        (None, Some(CaptionReadings::Off), "[screen]\ncaption_readings='off'"),
        (
            Some(true),
            Some(CaptionReadings::Auto),
            "[screen]\ncaptions=true\ncaption_readings='auto'",
        ),
    ] {
        let patch = SettingsOverlay::default().with_screen(SettingsScreen {
            captions,
            caption_readings: readings,
            clock: None,
        });
        assert_eq!(patch, overlay(stored), "{stored}");
        assert_eq!(overlay(&patch.to_toml_string().unwrap()), patch);
    }
    assert_eq!(SettingsOverlay::default().to_toml_string().unwrap(), "");
}

#[test]
fn screen_settings_caption_values_are_typed_and_other_screen_keys_refused() {
    for (input, expected) in [
        ("[screen]\ncaptions='false'", "screen.captions: invalid type or value"),
        ("[screen]\ncaptions=0", "screen.captions: invalid type or value"),
        (
            "[screen]\ncaption_readings='on'",
            "screen.caption_readings: invalid type or value",
        ),
        (
            "[screen]\ncaption_readings='Off'",
            "screen.caption_readings: invalid type or value",
        ),
        ("[screen]\nclock='off'", "screen.clock: invalid type or value"),
        ("[screen]\ncaption_linger_ms=100", "screen: unknown field"),
        ("[screen]\nmouth_delay_ms=40", "screen: unknown field"),
        (
            "[screen]\npairing_token_file='SYNTHETIC_VALUE'",
            "screen: unknown field",
        ),
        ("screen=true", "screen: expected table"),
    ] {
        let error = SettingsOverlay::from_toml_str(input).unwrap_err();
        assert_eq!(error.to_string(), expected, "{input}");
        assert!(!format!("{error:?}").contains("SYNTHETIC_VALUE"));
    }
}

#[test]
fn screen_settings_clock_overrides_the_base_and_round_trips() {
    let base = BridgeConfig::from_toml_str(MINIMAL).unwrap();
    assert!(base.screen.clock);
    let off = overlay("[screen]\nclock=false");
    assert_eq!(
        off,
        SettingsOverlay::default().with_screen(SettingsScreen {
            clock: Some(false),
            ..SettingsScreen::default()
        })
    );
    assert!(!off.apply_to(&base).unwrap().screen.clock);
    // A later caption edit keeps the clock leaf, and the file reloads equal.
    let both = off.merge(&overlay("[screen]\ncaptions=false"));
    let encoded = both.to_toml_string().unwrap();
    assert_eq!(encoded, "[screen]\ncaptions = false\nclock = false\n");
    assert_eq!(overlay(&encoded), both);
    let on = both.merge(&overlay("[screen]\nclock=true"));
    let effective = on.apply_to(&base).unwrap();
    assert!(effective.screen.clock);
    assert!(!effective.screen.captions);
}
