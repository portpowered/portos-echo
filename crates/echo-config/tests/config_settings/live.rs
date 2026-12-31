use super::{BridgeConfig, MINIMAL, overlay};
use echo_config::{LiveProtocol, SettingsLive, SettingsOverlay};

#[test]
fn voice_model_settings_override_the_base_and_merge_sparsely() {
    let base = MINIMAL.replace("[live]\n", "[live]\nrealtime_voice='cedar'\n");
    let base = BridgeConfig::from_toml_str(&base).unwrap();
    let realtime = overlay("[live]\nprotocol='realtime'");
    let effective = realtime.apply_to(&base).unwrap();
    assert_eq!(
        (
            effective.live.protocol,
            effective.live.realtime_model.as_str(),
            effective.live.realtime_voice.as_str(),
            effective.live.realtime_effort.as_str(),
            effective.vision.stream,
        ),
        (LiveProtocol::Realtime, "gpt-realtime-2.1", "cedar", "minimal", false)
    );
    assert_eq!(effective.live.credential_file, base.live.credential_file);

    let all = realtime.merge(&overlay(
        "[live]\nrealtime_model='gpt-realtime-2'\nrealtime_voice='marin'\nrealtime_effort='low'\n[vision]\nstream=true",
    ));
    let encoded = all.to_toml_string().unwrap();
    assert_eq!(
        encoded,
        "[live]\nprotocol = \"realtime\"\nrealtime_effort = \"low\"\nrealtime_model = \"gpt-realtime-2\"\nrealtime_voice = \"marin\"\n\n[vision]\nstream = true\n"
    );
    assert_eq!(overlay(&encoded), all);
    let effective = all.apply_to(&base).unwrap();
    assert_eq!(
        (
            effective.live.realtime_model.as_str(),
            effective.live.realtime_voice.as_str(),
            effective.live.realtime_effort.as_str(),
            effective.vision.stream
        ),
        ("gpt-realtime-2", "marin", "low", true)
    );
    // GPT-Live with the camera view on loads, as in the base file; the bridge
    // streams the camera only on a realtime call.
    let live = all.merge(&overlay("[live]\nprotocol='live'"));
    let effective = live.apply_to(&base).unwrap();
    assert_eq!(
        (effective.live.protocol, effective.vision.stream),
        (LiveProtocol::Live, true)
    );
    assert_eq!(effective.vision.keep_frames, base.vision.keep_frames);
}

/// Owner, 2026-12-23: a saved protocol wins over the API key's own default,
/// and Settings that never chose one leaves that default alone.
#[test]
fn a_saved_protocol_wins_over_the_api_key_default() {
    let base = BridgeConfig::from_toml_str(&MINIMAL.replace("[live]\n", "[live]\nmode='api_key'\n")).unwrap();
    for (saved, protocol) in [
        ("[live]\nlive_voice='cedar'", LiveProtocol::LiveApi),
        ("[live]\nprotocol='live'", LiveProtocol::Live),
        ("[live]\nprotocol='realtime'", LiveProtocol::Realtime),
    ] {
        assert_eq!(
            overlay(saved).apply_to(&base).unwrap().live.protocol,
            protocol,
            "{saved}"
        );
    }
}

#[test]
fn voice_model_patch_builds_the_same_overlay_as_stored_text() {
    let patch = SettingsOverlay::default().with_live(SettingsLive {
        protocol: Some(LiveProtocol::Live),
        vision_stream: Some(false),
        ..SettingsLive::default()
    });
    assert_eq!(patch, overlay("[live]\nprotocol='live'\n[vision]\nstream=false"));
    assert_eq!(overlay(&patch.to_toml_string().unwrap()), patch);
}

#[test]
fn voice_model_settings_are_validated_like_the_base_without_values() {
    let base = BridgeConfig::from_toml_str(MINIMAL).unwrap();
    for (input, expected) in [
        (
            "[live]\nprotocol='SYNTHETIC_VALUE'",
            "live.protocol: invalid type or value",
        ),
        ("[live]\nprotocol=true", "live.protocol: invalid type or value"),
        (
            "[vision]\nstream='SYNTHETIC_VALUE'",
            "vision.stream: invalid type or value",
        ),
        ("[live]\ncredential_file='SYNTHETIC_VALUE'", "live: unknown field"),
        ("[vision]\nkeep_frames=1", "vision: unknown field"),
    ] {
        let error = SettingsOverlay::from_toml_str(input).unwrap_err();
        assert_eq!(error.to_string(), expected, "{input}");
        assert!(!format!("{error:?}").contains("SYNTHETIC_VALUE"));
    }
    for (input, expected) in [
        (
            "[live]\nrealtime_model='Model SYNTHETIC_VALUE'",
            "live.realtime_model: expected a realtime model name",
        ),
        (
            "[live]\nrealtime_model=''",
            "live.realtime_model: expected a realtime model name",
        ),
        (
            "[live]\nrealtime_voice='SYNTHETIC_VALUE'",
            "live.realtime_voice: expected a realtime voice name",
        ),
        (
            "[live]\nrealtime_effort='SYNTHETIC_VALUE'",
            "live.realtime_effort: expected minimal, low, medium, high or xhigh",
        ),
    ] {
        let error = overlay(input).apply_to(&base).unwrap_err();
        assert_eq!(error.to_string(), expected, "{input}");
        assert!(!format!("{error:?}").contains("SYNTHETIC_VALUE"));
    }
}
