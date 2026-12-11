use super::*;

/// A frame with the clock shown, as every frame was before the setting.
pub(crate) fn shown(seq: u64, state: UiState) -> ScreenFrame {
    ScreenFrame {
        seq,
        state,
        hide_clock: false,
        self_view: None,
    }
}

#[test]
fn screen_frame_self_view_round_trips() -> Result<(), Box<dyn Error>> {
    use serde_json::{from_value, json, to_value};

    for (visible, corner, size) in [(true, "bottom_right", "small"), (false, "top_left", "medium")] {
        let wire = json!({"seq":u64::MAX,"state":{"state":"connected"},"hide_clock":true,
            "self_view":{"visible":visible,"corner":corner,"size":size}});
        let frame: ScreenFrame = from_value(wire.clone())?;
        assert_eq!(
            (frame.seq, frame.state.clone(), frame.hide_clock),
            (u64::MAX, UiState::Connected, true)
        );
        assert_eq!(to_value(frame)?, wire);
    }
    let bad = json!({"seq":7,"state":{"state":"connected"},
        "self_view":{"visible":true,"corner":"bottom_left","size":"large"}});
    assert!(from_value::<ScreenFrame>(bad).is_err());
    Ok(())
}

#[test]
fn screen_frame_without_self_view_omits_key() -> Result<(), Box<dyn Error>> {
    round_trip(
        &shown(7, UiState::Connected),
        r#"{"seq":7,"state":{"state":"connected"}}"#,
    )
}

#[test]
fn screen_frame_rejects_null_self_view() {
    let wire = r#"{"seq":7,"state":{"state":"connected"},"self_view":null}"#;
    assert!(serde_json::from_str::<ScreenFrame>(wire).is_err());
}

#[test]
fn settings_v2_screen_patch_is_sparse_and_strict() -> Result<(), Box<dyn Error>> {
    use echo_screen_contract::settings_v2::{
        CaptionReadingsV2 as Readings, ScreenPatchV2, ScreenValuesV2, SettingsPatchV2,
    };
    use serde_json::{Value, from_value, json, to_value};

    let body = |screen| json!({"version":2,"settings":{"screen":screen}});
    for (screen, captions, readings, clock) in [
        (json!({"captions":false}), Some(false), None, None),
        (json!({"caption_readings":"off"}), None, Some(Readings::Off), None),
        (json!({"clock":false}), None, None, Some(false)),
        (
            json!({"captions":true,"caption_readings":"auto","clock":true}),
            Some(true),
            Some(Readings::Auto),
            Some(true),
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
                clock,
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
        json!({"clock":Value::Null}),
        json!({"clock":"off"}),
    ] {
        assert!(from_value::<SettingsPatchV2>(body(screen)).is_err());
    }
    let values = |clock| ScreenValuesV2 {
        captions: true,
        caption_readings: Readings::Auto,
        clock,
    };
    round_trip(
        &values(false),
        r#"{"captions":true,"caption_readings":"auto","clock":false}"#,
    )?;
    assert!(from_value::<ScreenValuesV2>(json!({"captions":true,"caption_readings":"auto"})).is_err());
    Ok(())
}

/// Settings turned the clock off: the frame says so; otherwise the field is
/// absent, so a frame from before the setting reads as shown.
#[test]
fn a_frame_hides_the_clock_only_when_settings_say_so() -> Result<(), Box<dyn Error>> {
    let frame = |hide_clock| ScreenFrame {
        seq: 7,
        state: UiState::Connected,
        hide_clock,
        self_view: None,
    };
    round_trip(
        &frame(true),
        r#"{"seq":7,"state":{"state":"connected"},"hide_clock":true}"#,
    )?;
    round_trip(&frame(false), r#"{"seq":7,"state":{"state":"connected"}}"#)?;
    assert_eq!(
        serde_json::from_str::<ScreenFrame>(r#"{"seq":7,"state":{"state":"connected"},"hide_clock":false}"#)?,
        frame(false)
    );
    assert!(serde_json::from_str::<ScreenFrame>(r#"{"seq":7,"state":{"state":"connected"},"hide_clock":1}"#).is_err());
    Ok(())
}
