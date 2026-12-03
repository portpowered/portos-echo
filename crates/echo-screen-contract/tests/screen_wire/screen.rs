use super::*;

#[test]
fn settings_v2_screen_captions_patch_is_sparse_and_strict() -> Result<(), Box<dyn Error>> {
    use echo_screen_contract::settings_v2::{
        CaptionReadingsV2 as Readings, ScreenPatchV2, ScreenValuesV2, SettingsPatchV2,
    };
    use serde_json::{Value, from_value, json, to_value};

    let body = |screen| json!({"version":2,"settings":{"screen":screen}});
    for (screen, captions, readings) in [
        (json!({"captions":false}), Some(false), None),
        (json!({"caption_readings":"off"}), None, Some(Readings::Off)),
        (
            json!({"captions":true,"caption_readings":"auto"}),
            Some(true),
            Some(Readings::Auto),
        ),
    ] {
        let wire = body(screen.clone());
        let patch: SettingsPatchV2 = from_value(wire.clone())?;
        assert!(patch.settings.valid_shape(), "{screen}");
        assert_eq!(
            patch.settings.screen,
            Some(ScreenPatchV2 {
                captions,
                caption_readings: readings,
            })
        );
        assert_eq!(to_value(patch)?, wire);
    }
    let empty: SettingsPatchV2 = from_value(body(json!({})))?;
    assert!(!empty.settings.valid_shape());
    for screen in [
        json!({"captions":Value::Null}),
        json!({"captions":"false"}),
        json!({"caption_readings":Value::Null}),
        json!({"caption_readings":"on"}),
        json!({"caption_readings":"Auto"}),
        json!({"caption_linger_ms":2500}),
    ] {
        assert!(from_value::<SettingsPatchV2>(body(screen)).is_err());
    }
    round_trip(
        &ScreenValuesV2 {
            captions: true,
            caption_readings: Readings::Auto,
        },
        r#"{"captions":true,"caption_readings":"auto"}"#,
    )
}
