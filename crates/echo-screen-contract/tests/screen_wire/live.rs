use super::*;

#[test]
fn settings_v2_live_patch_is_sparse_and_strict() -> Result<(), Box<dyn Error>> {
    use echo_screen_contract::settings_v2::{LivePatchV2, LiveProtocolV2, SettingsPatchV2, SpeechEagernessV2};
    use serde_json::{Value, from_value, json, to_value};

    let body = |live| json!({"version":2,"settings":{"live":live}});
    for (live, expected) in [
        (
            json!({"protocol":"realtime"}),
            LivePatchV2 {
                protocol: Some(LiveProtocolV2::Realtime),
                ..LivePatchV2::default()
            },
        ),
        (
            json!({"protocol":"live","realtime_model":"gpt-realtime-2.1","realtime_voice":"marin",
                "realtime_effort":"low","vision_stream":false}),
            LivePatchV2 {
                protocol: Some(LiveProtocolV2::Live),
                realtime_model: Some("gpt-realtime-2.1".into()),
                realtime_voice: Some("marin".into()),
                realtime_effort: Some("low".into()),
                vision_stream: Some(false),
                ..LivePatchV2::default()
            },
        ),
        (
            json!({"protocol":"live_api","live_voice":"cedar","speech_eagerness":"high"}),
            LivePatchV2 {
                protocol: Some(LiveProtocolV2::LiveApi),
                live_voice: Some("cedar".into()),
                speech_eagerness: Some(SpeechEagernessV2::High),
                ..LivePatchV2::default()
            },
        ),
    ] {
        let wire = body(live.clone());
        let patch: SettingsPatchV2 = from_value(wire.clone())?;
        assert!(patch.settings.valid_shape(), "{live}");
        assert_eq!(patch.settings.live, Some(expected));
        assert_eq!(to_value(patch)?, wire);
    }
    let empty: SettingsPatchV2 = from_value(body(json!({})))?;
    assert!(!empty.settings.valid_shape());
    for live in [
        json!({"protocol":Value::Null}),
        json!({"protocol":"Realtime"}),
        json!({"protocol":"v2"}),
        json!({"speech_eagerness":"auto"}),
        json!({"vision_stream":"true"}),
        json!({"realtime_model":7}),
        json!({"realtime_effort":Value::Null}),
        json!({"mode":"api_key"}),
    ] {
        assert!(from_value::<SettingsPatchV2>(body(live)).is_err());
    }
    Ok(())
}

#[test]
fn settings_v2_live_values_name_every_field() -> Result<(), Box<dyn Error>> {
    use echo_screen_contract::settings_v2::{LiveProtocolV2, LiveValuesV2, SpeechEagernessV2};
    use serde_json::{from_value, json};

    round_trip(
        &LiveValuesV2 {
            protocol: LiveProtocolV2::Realtime,
            live_voice: "marin".into(),
            speech_eagerness: SpeechEagernessV2::Medium,
            realtime_model: "gpt-realtime-2.1".into(),
            realtime_voice: "marin".into(),
            realtime_effort: "minimal".into(),
            vision_stream: true,
        },
        concat!(
            r#"{"protocol":"realtime","live_voice":"marin","speech_eagerness":"medium","realtime_model":"gpt-realtime-2.1","realtime_voice":"marin","#,
            r#""realtime_effort":"minimal","vision_stream":true}"#
        ),
    )?;
    assert!(from_value::<LiveValuesV2>(json!({"protocol":"live"})).is_err());
    Ok(())
}
