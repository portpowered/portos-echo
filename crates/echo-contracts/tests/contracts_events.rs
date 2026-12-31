//! T2 exact synthetic task/Live messages; uncaptured Wyoming arms are synthetic.
use echo_contracts::endpoint::{
    AdjustVolume, AssistantReport, AssistantState, ECHO_PLUGIN_ID, EndSession, EndSessionReply, EndedReason, Frame,
    InstallRequest, RETIRED_PLUGIN_ID, Reply, Report, SessionEnded, SessionOrigin, SetOutputMute, SetVolume,
    SpeakerReport, StartSession, StartSessionReply, VERSION, WhenActive, screen::MAX_REASON, wire,
};
use echo_contracts::{ids::DelegationId, live::*, wyoming::*};
use serde_json::to_value;
use serde_json::{Value, json};

mod endpoint;

#[test]
fn endpoint_speaker_payloads_take_numbers_and_boolean_output_mute() {
    let set: SetVolume = serde_json::from_value(json!({"volume":40.5})).unwrap();
    let adjust: AdjustVolume = serde_json::from_value(json!({"volumeDelta":-20})).unwrap();
    let mute: SetOutputMute = serde_json::from_value(json!({"mute":true})).unwrap();
    assert_eq!((set.volume, adjust.volume_delta, mute.mute), (40.5, -20.0, true));
    assert!(serde_json::from_value::<AdjustVolume>(json!({"delta":-20})).is_err());
    assert!(serde_json::from_value::<AdjustVolume>(json!({"volumeDelta":"20"})).is_err());
    assert!(serde_json::from_value::<SetOutputMute>(json!({"muted":true})).is_err());
}

#[test]
fn provisional_live_tags_targets_and_extras() {
    for (target, expected_target) in [
        ("client", DelegationTarget::Client),
        ("responses", DelegationTarget::Responses),
    ] {
        let wire = json!({"type":"session.delegation.created", "delegation": {
            "id":"delegation-1", "target":target,"opaque":[1,2]}, "outer":true});
        let event: LiveEvent = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(
            event,
            LiveEvent::DelegationCreated {
                delegation: Delegation {
                    id: DelegationId::new("delegation-1").unwrap(),
                    target: expected_target,
                    extra: [("opaque".into(), json!([1, 2]))].into(),
                },
                extra: [("outer".into(), json!(true))].into(),
            }
        );
        assert_eq!(serde_json::to_value(&event).unwrap(), wire);
    }
    for wire in [
        json!({"type":"session.commentary.append","delegation_id":"delegation-1","text":"result","extra":3}),
        json!({"type":"session.created","session":{"opaque":true}}),
        json!({"type":"error","error":{"message":"synthetic"}}),
    ] {
        let event: LiveEvent = serde_json::from_value(wire.clone()).unwrap();
        assert!(!matches!(event, LiveEvent::Other(_)));
        assert_eq!(serde_json::to_value(&event).unwrap(), wire);
    }
}

#[test]
fn unknown_live_values_and_wyoming_tags_survive() {
    for wire in [
        json!({"type":"future","nested":[null,true]}),
        json!(42),
        json!(["future"]),
        Value::Null,
        json!({}),
        json!({"type":5}),
    ] {
        let event: LiveEvent = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(event, LiveEvent::Other(wire.clone()));
        assert_eq!(serde_json::to_value(event).unwrap(), wire);
    }
    for data in [Value::Null, json!([1, true]), json!({"opaque":"value"})] {
        let wire = json!({"type":"future","data":data});
        let event: WyomingEvent = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(event, WyomingEvent::Other("future".into(), data));
        assert_eq!(serde_json::to_value(event).unwrap(), wire);
    }
}

#[test]
fn known_malformed_messages_are_errors() {
    for wire in [
        json!({"type":"session.delegation.created"}),
        json!({"type":"session.delegation.created","delegation":{"id":"","target":"client"}}),
        json!({"type":"session.delegation.created","delegation":{"id":"d","target":"unknown"}}),
        json!({"type":"session.commentary.append","delegation_id":"d","text":7}),
        json!({"type":"session.commentary.append","text":"missing"}),
    ] {
        assert!(serde_json::from_value::<LiveEvent>(wire).is_err());
    }
    for kind in ["audio-start", "audio-chunk", "run-pipeline"] {
        for data in [Value::Null, json!({}), json!({"rate":"bad","width":2,"channels":1})] {
            let header: Header = serde_json::from_value(json!({"type":kind,"data":data})).unwrap();
            assert!(
                Event {
                    header,
                    data: None,
                    payload: vec![]
                }
                .typed()
                .is_err()
            );
        }
    }
}

#[test]
fn uncaptured_wyoming_tags_are_opaque_named_arms() {
    for kind in ["detection", "transcript", "voice-stopped", "error"] {
        let wire = json!({"type":kind,"data":{"synthetic":[1,"x"]}});
        let event: WyomingEvent = serde_json::from_value(wire.clone()).unwrap();
        let actual = match &event {
            WyomingEvent::Detection(_) => "detection",
            WyomingEvent::Transcript(_) => "transcript",
            WyomingEvent::VoiceStopped(_) => "voice-stopped",
            WyomingEvent::Error(_) => "error",
            _ => "unexpected",
        };
        assert_eq!(actual, kind);
        assert_eq!(serde_json::to_value(event).unwrap(), wire);
    }
}

#[test]
fn external_data_replaces_non_object_and_missing_inline() {
    for inline in [None, Some(json!(3)), Some(json!({"inline":true}))] {
        let header = Header {
            r#type: "future".into(),
            data: inline,
            data_length: 0,
            payload_length: 0,
        };
        let event = Event {
            header,
            data: Some(json!(["external"])),
            payload: vec![],
        };
        assert_eq!(
            event.typed().unwrap(),
            WyomingEvent::Other("future".into(), json!(["external"]))
        );
    }
}

#[test]
fn endpoint_start_command_frame_names_interface_device_and_id() {
    let text = "é".repeat(2_000);
    let frame: Frame = serde_json::from_value(json!({
        "header": {"namespace":"port1/systems/zero/capability-interfaces/assistant-session",
            "name":"start-session","version":VERSION,"id":"request-1"},
        "body": {"initialText":text,"reason":"synthetic reason"},
        "context": {"deviceId":"synthetic-device","sentAt":"2026-11-21T12:00:00Z"}
    }))
    .unwrap();
    assert_eq!(frame.header.interface(), Some("assistant-session"));
    assert_eq!(frame.header.name, "start-session");
    assert_eq!(frame.header.version, "1.0");
    assert_eq!(frame.header.id, "request-1");
    assert_eq!(frame.context.device_id, "synthetic-device");
    let payload: StartSession = serde_json::from_value(frame.body).unwrap();
    assert_eq!(payload.initial_text.as_deref(), Some(text.as_str()));
    assert!(payload.listen);
    assert_eq!(payload.reason, "synthetic reason");
    assert_eq!(payload.context, None);
    assert_eq!(payload.when_active, WhenActive::Deliver);
}

#[test]
fn endpoint_command_rejects_bad_wire_types() {
    for payload in [
        json!({"initialText":"missing reason"}),
        json!({"reason":"test","initialText":null}),
        json!({"reason":"test","initialText":"x".repeat(2_001)}),
        json!({"reason":"test","listen":"false"}),
    ] {
        assert!(serde_json::from_value::<StartSession>(payload).is_err());
    }
    let mic: StartSession = serde_json::from_value(json!({"reason":"mic","listen":false})).unwrap();
    assert_eq!(mic.initial_text, None);
    assert!(!mic.listen);
    assert_eq!(mic.context, None);
    assert_eq!(mic.when_active, WhenActive::Deliver);
    let missing_context = json!({
        "header":{"namespace":"assistant-session","name":"end-session","version":VERSION,"id":"request-2"},
        "body":{}
    });
    assert!(serde_json::from_value::<Frame>(missing_context).is_err());
    let legacy: Frame = serde_json::from_value(json!({
        "header":{"namespace":"assistant-session","name":"end-session","version":VERSION,"id":"request-2"},
        "context":{"deviceId":"synthetic-device"}
    }))
    .unwrap();
    assert_eq!(legacy.header.interface(), None);
}

/// The generic route message a report becomes, for the synthetic route.
fn wire(report: &Report) -> Value {
    to_value(wire::message("synthetic-device", report)).unwrap_or_default()
}

const CI: &str = "port1/systems/zero/capability-interfaces/";

#[test]
fn endpoint_session_replies_are_declared_responses_correlated_by_the_command_id() {
    let start = Report::reply(
        "request-1",
        Reply::StartSession(StartSessionReply::admitted("session-1", AssistantState::Thinking)),
    );
    assert_eq!(
        wire(&start),
        json!({
            "header":{"namespace":format!("{CI}assistant-session"),"name":"start-session-response","version":"1.0"},
            "target":{"type":"ROUTE","value":"synthetic-device"},
            "context":{"correlationToken":"request-1"},
            "payload":{"sessionId":"session-1","state":"THINKING","delivery":"STARTED"}
        })
    );
    let end: EndSession = serde_json::from_value(json!({"sessionId":"session-1"})).unwrap();
    assert_eq!(end.session_id, "session-1");
    for (muted, state) in [(false, "IDLE"), (true, "MUTED")] {
        let reply = wire(&Report::reply(
            "request-2",
            Reply::EndSession(EndSessionReply::closed(muted)),
        ));
        assert_eq!(
            (&reply["header"]["name"], &reply["payload"]),
            (&json!("end-session-response"), &json!({"state":state}))
        );
    }
    let missing = wire(&Report::reply("request-3", Reply::refused("NOT_FOUND")));
    assert_eq!(missing["header"]["namespace"], format!("{CI}control-routes-provider"));
    assert_eq!(missing["header"]["name"], "error-dispatch");
    assert_eq!(
        missing["payload"],
        json!({"error":{"type":"ENDPOINT_UNREACHABLE","family":"ENDPOINT_NOT_FOUND","code":"NOT_FOUND",
            "message":"The Echo has no such target; refresh and retry."}})
    );
    let busy = wire(&Report::reply(
        "request-4",
        Reply::busy("session-1", SessionOrigin::Wake),
    ));
    assert_eq!(
        busy["payload"]["error"],
        json!({"type":"ENDPOINT_BUSY","family":"ENDPOINT_STATE_CONFLICT","code":"BUSY",
            "message":"sessionId=session-1 origin=WAKE"})
    );
    assert_eq!(busy["context"]["correlationToken"], "request-4");
}

#[test]
fn every_reason_code_has_one_dispatch_error() {
    for (code, kind, family) in [
        ("CAMERA_BUSY", "ENDPOINT_BUSY", "ENDPOINT_STATE_CONFLICT"),
        ("SHUTTERED", "NOT_SUPPORTED_IN_CURRENT_MODE", "ENDPOINT_STATE_CONFLICT"),
        (
            "CAMERA_MUTED",
            "NOT_SUPPORTED_IN_CURRENT_MODE",
            "ENDPOINT_STATE_CONFLICT",
        ),
        ("NOT_READY", "PROVIDER_SERVICE_UNAVAILABLE", "PROVIDER_UNAVAILABLE"),
        ("UNSUPPORTED_COMMAND", "INVALID_DIRECTIVE", "REQUEST_INVALID"),
        ("TIMEOUT", "PROVIDER_TIMEOUT", "PROVIDER_TIMEOUT"),
        ("SOMETHING_NEW", "PROVIDER_INTERNAL_ERROR", "PROVIDER_BAD_RESPONSE"),
    ] {
        let (got_kind, got_family, _) = wire::dispatch(code);
        assert_eq!((got_kind, got_family), (kind, family), "{code}");
    }
    // The camera refusal a muted Echo Show 5 sends Port OS (its mute cuts the camera).
    assert_eq!(
        wire::dispatch("CAMERA_MUTED").2,
        "The Echo is muted; unmute it to use the camera."
    );
    let mut codes: Vec<_> = wire::ERRORS.iter().map(|(code, ..)| code).collect();
    codes.sort_unstable();
    codes.dedup();
    assert_eq!(codes.len(), wire::ERRORS.len(), "one row per code");
}

/// Port OS's host decodes an error-dispatch body as exactly `{"error": PluginDispatchError}`, rejects unknown fields,
/// and requires a non-empty `code` and `message` and a consistent `type`/`family` pair from its closed enums.
#[test]
fn every_refusal_is_a_dispatch_error_port_os_accepts() {
    const ENDPOINT: &[&str] = &[
        "REQUEST_INVALID",
        "ENDPOINT_NOT_FOUND",
        "ENDPOINT_STATE_CONFLICT",
        "ENDPOINT_UNAVAILABLE",
    ];
    // The families each PluginDispatchErrorType pairs with; a provider failure names its provider family.
    let families = |kind: &str| -> &[&str] {
        match kind {
            "PROVIDER_SERVICE_UNAVAILABLE" => &["PROVIDER_UNAVAILABLE"],
            "PROVIDER_TIMEOUT" => &["PROVIDER_TIMEOUT"],
            "PROVIDER_INTERNAL_ERROR" => &["PROVIDER_BAD_RESPONSE"],
            "RATE_LIMIT_EXCEEDED" => &["RATE_LIMIT"],
            "AUTHORIZATION_CREDENTIAL_INVALID"
            | "AUTHORIZATION_CREDENTIAL_EXPIRED"
            | "AUTHORIZATION_ACCESS_REVOKED" => &["AUTHENTICATION"],
            "INSUFFICIENT_PERMISSIONS" => &["PERMISSION"],
            "ENDPOINT_UNREACHABLE"
            | "BRIDGE_UNREACHABLE"
            | "CLOUD_CONTROL_DISABLED"
            | "ENDPOINT_BUSY"
            | "ENDPOINT_LOW_POWER"
            | "INVALID_DIRECTIVE"
            | "INVALID_VALUE"
            | "VALUE_OUT_OF_RANGE"
            | "NOT_SUPPORTED_IN_CURRENT_MODE"
            | "MAP_NOT_ACTIVE" => ENDPOINT,
            _ => &[],
        }
    };
    let refusals = wire::ERRORS
        .iter()
        .map(|(code, ..)| Reply::refused(code))
        .chain([
            Reply::refused("SOMETHING_NEW"),
            Reply::invalid(None),
            Reply::invalid(Some("/expression".into())),
            Reply::invalid_because(Some("/expression".into()), "a face is a string"),
            Reply::invalid_because(None, " "),
        ])
        .chain([Reply::busy("session-1", SessionOrigin::Remote)]);
    for refusal in refusals {
        let sent = wire(&Report::reply("request-1", refusal));
        assert_eq!(sent["header"]["name"], "error-dispatch");
        let body = sent["payload"].as_object().unwrap();
        assert_eq!(body.keys().collect::<Vec<_>>(), ["error"]);
        let error = body["error"].as_object().unwrap();
        let mut keys: Vec<_> = error.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["code", "family", "message", "type"], "{error:?}");
        let family = error["family"].as_str().unwrap();
        assert!(families(error["type"].as_str().unwrap()).contains(&family), "{error:?}");
        assert!(!error["code"].as_str().unwrap().is_empty(), "{error:?}");
        assert!(!error["message"].as_str().unwrap().trim().is_empty(), "{error:?}");
    }
}

#[test]
fn an_invalid_request_says_where_and_what_is_wrong() {
    let message = |reply| wire(&Report::reply("request-1", reply))["payload"]["error"]["message"].clone();
    let field = Some("/a2ui/0".to_owned());
    let fixed = wire::dispatch("INVALID_REQUEST").2;
    assert_eq!(message(Reply::invalid(None)), fixed);
    assert_eq!(message(Reply::invalid(field.clone())), "/a2ui/0");
    assert_eq!(
        message(Reply::invalid_because(field.clone(), "missing field `text`")),
        "/a2ui/0: missing field `text`"
    );
    assert_eq!(
        message(Reply::invalid_because(None, " missing field `text` ")),
        "missing field `text`"
    );
    assert_eq!(message(Reply::invalid_because(field, " ")), "/a2ui/0");
    assert_eq!(message(Reply::invalid_because(None, "")), fixed);
    let long = "é".repeat(MAX_REASON + 1);
    assert_eq!(message(Reply::invalid_because(None, &long)), "é".repeat(MAX_REASON));
}

#[test]
fn endpoint_state_is_an_attribute_report_with_the_session_only_while_active() {
    let report = Report {
        sampled_at_ms: Some(1_800_000_000_125),
        speaker: Some(SpeakerReport {
            volume: 40,
            muted: false,
        }),
        assistant: Some(AssistantReport::new(
            AssistantState::Listening,
            Some(("session-1", SessionOrigin::Remote)),
        )),
        ..Report::default()
    };
    let attribute = |interface: &str, name: &str, value: Value| {
        json!({"namespace":format!("{CI}{interface}"),"name":name,"version":"1.0","value":{"value":value},
            "sampledAt":"2027-01-15T08:00:00.125Z"})
    };
    assert_eq!(
        wire(&report),
        json!({
            "header":{"namespace":format!("{CI}control-routes-provider"),"name":"attribute-report","version":"1.0"},
            "target":{"type":"ROUTE","value":"synthetic-device"},
            "payload":{"items":[{"associatedPluginRouteId":"synthetic-device","attributes":[
                attribute("speaker", "volume", json!(40)),
                attribute("speaker", "muted", json!(false)),
                attribute("assistant-session", "state", json!("LISTENING")),
                attribute("assistant-session", "session-id", json!("session-1")),
                attribute("assistant-session", "origin", json!("REMOTE")),
            ]}]}
        })
    );
    let idle = Report {
        assistant: Some(AssistantReport::new(
            AssistantState::Idle,
            Some(("session-1", SessionOrigin::Wake)),
        )),
        ..Report::default()
    };
    let item = &wire(&idle)["payload"]["items"][0];
    assert_eq!(item["attributes"].as_array().unwrap().len(), 1, "state only");
    assert!(
        item.get("unavailableAttributes").is_none(),
        "idle omits the session id and origin"
    );
    assert_eq!(wire::rfc3339(0).unwrap(), "1970-01-01T00:00:00.000Z");
    assert_eq!(wire::rfc3339(951_825_600_000).unwrap(), "2000-02-29T12:00:00.000Z");
}

#[test]
fn endpoint_snapshot_format_is_optional_and_the_reply_is_inline_media() {
    use echo_contracts::endpoint::{GetSnapshot, SnapshotFormat, SnapshotReply};

    let request: GetSnapshot = serde_json::from_value(json!({"responseFormat":"BASE64"})).unwrap();
    assert!(matches!(request.response_format, Some(SnapshotFormat::Base64)));
    let request: GetSnapshot = serde_json::from_value(json!({"responseFormat":"URL"})).unwrap();
    assert!(matches!(request.response_format, Some(SnapshotFormat::Url)));
    let request: GetSnapshot = serde_json::from_value(json!({})).unwrap();
    assert!(request.response_format.is_none());
    assert!(serde_json::from_value::<GetSnapshot>(json!({"responseFormat":"base64"})).is_err());
    let mut reply = Report::reply(
        "snapshot-1",
        Reply::Snapshot(SnapshotReply {
            width: 2,
            height: 1,
            data: "AA==".into(),
        }),
    );
    reply.sampled_at_ms = Some(1_800_000_000_125);
    let message = wire(&reply);
    assert_eq!(message["header"]["name"], "get-snapshot-response");
    assert_eq!(
        message["payload"],
        json!({"image":{"mimeType":"image/jpeg","width":2,"height":1,"data":"AA=="},
            "timeOfSample":"2027-01-15T08:00:00.125Z"})
    );
}

#[test]
fn endpoint_session_ended_is_an_uncorrelated_event_that_preserves_identity() {
    let ended = Report {
        session_ended: Some(SessionEnded {
            session_id: "session-1".into(),
            origin: SessionOrigin::Wake,
            reason: EndedReason::Remote,
            ended_at: "2026-11-21T12:00:00Z".into(),
        }),
        ..Report::default()
    };
    assert_eq!(
        wire(&ended),
        json!({
            "header":{"namespace":format!("{CI}assistant-session"),"name":"session-ended","version":"1.0"},
            "target":{"type":"ROUTE","value":"synthetic-device"},
            "payload":{"sessionId":"session-1","origin":"WAKE","reason":"REMOTE","endedAt":"2026-11-21T12:00:00Z"}
        })
    );
}

#[test]
fn endpoint_pairing_uses_the_port_os_device_plugin_id() {
    let install = to_value(InstallRequest::new("synthetic-device", "Hall Echo", None)).unwrap();
    assert_eq!(install["pluginId"], ECHO_PLUGIN_ID);
    assert_eq!(
        ECHO_PLUGIN_ID,
        "port1/systems/zero/plugins/ba3ab3a3-c7ea-4eaa-90a7-4ecd28fe856f"
    );
    assert_ne!(ECHO_PLUGIN_ID, RETIRED_PLUGIN_ID);
    assert_eq!(install["principalId"], "~self");
    assert_eq!(
        install["pluginAuthenticationData"],
        json!({"deviceId":"synthetic-device","deviceName":"Hall Echo","model":"Echo Show"})
    );
}

#[test]
fn endpoint_route_pages_read_the_nested_pagination_context() {
    use echo_contracts::endpoint::RoutePage;
    let page = |body: Value| serde_json::from_value::<RoutePage>(body).unwrap();
    let nested = page(json!({"results":[],"paginationContext":{"nextToken":"abc123"}}));
    assert_eq!(nested.next_token(), Some("abc123"));
    // Port OS nests the cursor: a top-level `nextToken` is not read.
    assert_eq!(page(json!({"results":[],"nextToken":"abc123"})).next_token(), None);
    let empty = json!({"results":[],"paginationContext":{"nextToken":""}});
    assert_eq!(page(empty).next_token(), None);
    assert_eq!(page(json!({"results":[],"paginationContext":{}})).next_token(), None);
    assert_eq!(page(json!({"results":[],"paginationContext":null})).next_token(), None);
}

#[test]
fn endpoint_routes_match_the_device_and_the_current_auth_link() {
    use echo_contracts::endpoint::RoutePage;
    let route = |link: &str, endpoint: &str| {
        json!({"associatedPluginRouteId":"synthetic-device","associatedAuthLinkId":link,
            "associatedEndpointId":endpoint})
    };
    let stale = route("synthetic-old-link", "synthetic-old-endpoint");
    let current = route("synthetic-link", "synthetic-endpoint");
    let both: RoutePage = serde_json::from_value(json!({"results":[stale, current]})).unwrap();
    assert_eq!(
        both.endpoint_for("synthetic-device", "synthetic-link"),
        Some("synthetic-endpoint")
    );
    assert_eq!(both.endpoint_for("synthetic-other", "synthetic-link"), None);
    let only_stale: RoutePage = serde_json::from_value(json!({"results":[stale]})).unwrap();
    assert_eq!(only_stale.endpoint_for("synthetic-device", "synthetic-link"), None);
    let unlinked = json!({"associatedPluginRouteId":"synthetic-device","associatedEndpointId":"synthetic-endpoint"});
    let unlinked: RoutePage = serde_json::from_value(json!({"results":[unlinked]})).unwrap();
    assert_eq!(unlinked.endpoint_for("synthetic-device", "synthetic-link"), None);
}
