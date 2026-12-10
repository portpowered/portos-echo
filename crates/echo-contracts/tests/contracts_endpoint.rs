//! T2 endpoint request and response values.
use echo_contracts::endpoint::{AssistantState, StartSession, StartSessionReply};
use serde_json::{Value, from_value, json, to_value};

#[test]
fn start_session_context_round_trips() {
    let body = json!({"reason":"r","initialText":"t","context":{"kind":"alarm"}});
    let start: StartSession = from_value(body).unwrap();
    assert_eq!(start.reason, "r");
    assert_eq!(start.initial_text.as_deref(), Some("t"));
    assert!(start.listen);
}

#[test]
fn start_session_context_over_8_kib_refused() {
    let context = json!({"text":"a".repeat(8182)});
    assert_eq!(context.to_string().len(), 8193);
    assert_start_refused(json!({"reason":"r","context":context}), "context");
}

#[test]
fn start_session_context_must_be_object() {
    for context in [json!([1]), json!("text"), Value::Null] {
        assert_start_refused(json!({"reason":"r","context":context}), "map");
    }
}

#[test]
fn start_session_when_active_refuse_decodes() {
    let start: StartSession = from_value(json!({"reason":"r","whenActive":"REFUSE"})).unwrap();
    assert_eq!(start.reason, "r");
    assert_start_refused(json!({"reason":"r","whenActive":"refuse"}), "refuse");
}

#[test]
fn start_session_unknown_key_refused() {
    assert_start_refused(json!({"reason":"r","foo":1}), "foo");
}

fn assert_start_refused(body: Value, expected: &str) {
    let Err(error) = from_value::<StartSession>(body.clone()) else {
        panic!("accepted invalid start {body}");
    };
    assert!(error.to_string().contains(expected), "{error}");
}

#[test]
fn start_reply_serializes_delivery() {
    let start = StartSessionReply::admitted("s1", AssistantState::Thinking);
    assert_eq!(
        to_value(start).unwrap(),
        json!({"sessionId":"s1","state":"THINKING","delivery":"STARTED"})
    );
}
