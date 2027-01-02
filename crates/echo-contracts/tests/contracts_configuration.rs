use echo_contracts::endpoint::{CAPABILITY_PREFIX, Reply, Report, configuration as settings, wire};
use serde_json::json;

#[test]
fn a_runtime_change_is_sparse_and_rejects_missing_revision_nulls_and_credentials() {
    let edit = json!({"expectedRevision":"a".repeat(64),"changes":{"realtimeEffort":"low"}});
    let decoded: settings::UpdateConfiguration = serde_json::from_value(edit.clone()).unwrap();
    assert!(!decoded.changes.is_empty());
    assert_eq!(serde_json::to_value(&decoded).unwrap(), edit);
    for invalid in [
        json!({"changes":{"webSearch":"cached"}}),
        json!({"expectedRevision":"a".repeat(64),"changes":{"protocol":null}}),
        json!({"expectedRevision":"a".repeat(64),"changes":{"apiKey":"secret"}}),
        json!({"expectedRevision":"a".repeat(64),"changes":{"remoteMic":true}}),
        json!({"expectedRevision":"a".repeat(64),"changes":{},"force":true}),
    ] {
        assert!(serde_json::from_value::<settings::UpdateConfiguration>(invalid).is_err());
    }
    assert!(serde_json::from_value::<settings::GetInstructions>(json!({"target":"system"})).is_err());
    assert!(serde_json::from_value::<settings::GetConfiguration>(json!({"private":true})).is_err());
}

#[test]
fn instructions_reply_is_correlated_and_stale_errors_are_content_free() {
    let payload = settings::Instructions {
        target: settings::Target::Voice,
        revision: "b".repeat(64),
        text: "Answer concisely".into(),
    };
    let report = Report::reply("request", Reply::Instructions(Box::new(payload.clone())));
    let message = wire::message("route", &report);
    assert_eq!(
        message.header.namespace,
        format!("{CAPABILITY_PREFIX}{}", settings::INTERFACE)
    );
    assert_eq!(message.header.name, "instructions");
    assert_eq!(message.context.unwrap().correlation_token, "request");
    assert_eq!(message.payload, json!(payload));
    assert_eq!(message.payload["target"], "voice");
    let error = Report::reply("request", Reply::refused("STALE_CONFIGURATION"));
    let message = wire::message("route", &error);
    assert_eq!(message.header.name, wire::ERROR_DISPATCH);
    assert_eq!(message.payload["error"]["type"], "INVALID_VALUE");
    assert!(!message.payload.to_string().contains(&payload.text));
}
