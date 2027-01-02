use echo_contracts::endpoint::{
    CAPABILITY_PREFIX, Report,
    media::{self, Command, PlayUri, Playback, SourceType, State},
    wire::{self, RouteIdentity},
};
use serde_json::json;

#[test]
fn route_advertises_only_clear_audio_uri_playback() {
    let identity = RouteIdentity {
        device_id: "00000000-0000-4000-8000-000000000001",
        device_name: "Hall Echo",
        model: "Echo Show",
    };
    let interfaces = [media::interface()];
    let declaration = wire::declaration(identity, &interfaces);
    assert!(wire::declaration_within_bounds(&declaration, &interfaces));
    let route = &serde_json::to_value(declaration).unwrap()["payload"]["routes"][0];
    assert_eq!(
        route["interfaces"][0],
        json!({
            "name":format!("{CAPABILITY_PREFIX}media-player"),
            "version":"1.0",
            "configuration":{
                "supportsPlayURI":true,
                "supportedURISourceTypes":["FILE","LIVE_STREAM"],
                "supportedMediaTypes":["AUDIO"],
                "supportedFormats":["MP3","HLS"],
                "supportedPlaybackStates":["PLAYING","PAUSED","STOPPED","LOADING","ERROR"]
            }
        })
    );
}

#[test]
fn uri_requests_accept_live_or_file_and_reject_license_options() {
    let uri = "https://example.org/audio.mp3"; // lint-rules: allow-literal wire format only
    let file: PlayUri = serde_json::from_value(json!({"uri":uri})).unwrap();
    assert_eq!(file.source_type, SourceType::File);
    assert_eq!(file.offset_in_milliseconds, 0);
    let live: PlayUri = serde_json::from_value(json!({"uri":uri,"sourceType":"LIVE_STREAM"})).unwrap();
    assert_eq!(live.source_type, SourceType::LiveStream);
    assert_eq!(
        serde_json::to_value(Command::from(live)).unwrap(),
        json!({"action":"play-uri","uri":uri,"sourceType":"LIVE_STREAM","offsetInMilliseconds":0})
    );
    for invalid in [
        json!({"uri":uri,"licenseUrl":"https://example.org/key"}), // lint-rules: allow-literal wire format only
        json!({"uri":uri,"drm":"widevine"}),
        json!({"uri":uri,"sourceType":"DRM"}),
        json!({"uri":uri,"offsetInMilliseconds":-1}),
    ] {
        assert!(serde_json::from_value::<PlayUri>(invalid).is_err());
    }
}

#[test]
fn report_uses_the_scalar_state_and_structured_now_playing_contracts() {
    for state in [
        State::Playing,
        State::Paused,
        State::Loading,
        State::Stopped,
        State::Error,
    ] {
        let playback = Playback {
            state,
            title: Some("Field recording".into()),
            position_ms: Some(2001),
        };
        let report = Report {
            request_id: Some("request".into()),
            playback: Some(playback),
            ..Report::default()
        };
        let message = wire::message("route", &report);
        assert_eq!(message.context.unwrap().correlation_token, "request");
        let values = message.payload["items"][0]["attributes"].as_array().unwrap();
        assert_eq!(values.len(), 2);
        assert_eq!(values[0]["namespace"], format!("{CAPABILITY_PREFIX}media-player"));
        assert_eq!(values[0]["name"], "playback-state");
        assert_eq!(values[0]["value"], json!({"value":state}));
        assert_eq!(values[1]["name"], "now-playing");
        let expected = match state {
            State::Error | State::Stopped => json!({"active":false}),
            _ => json!({"active":true,"name":"Field recording","positionMs":2001}),
        };
        assert_eq!(values[1]["value"], expected);
    }
}
