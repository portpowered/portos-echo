//! T2 endpoint request and response values.
use echo_contracts::endpoint::{
    AssistantState, Delivery, Reply, Report, StartSession, StartSessionReply, WhenActive,
    capability::REMINDERS_PROVIDER,
    reminders::{
        CREATE_REMINDER, CREATE_REMINDER_RESPONSE, CreateReminder, CreateReminderResponse, DELETE_REMINDER,
        DELETE_REMINDER_RESPONSE, DeleteReminder, DeleteReminderResponse, LIST_REMINDERS, LIST_REMINDERS_RESPONSE,
        ListReminders, ListRemindersResponse, UPDATE_REMINDER, UPDATE_REMINDER_RESPONSE, UpdateReminder,
        UpdateReminderResponse,
    },
    wire,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, from_value, json, to_value};

#[test]
fn start_session_context_round_trips() {
    let body = json!({"reason":"r","initialText":"t","context":{"kind":"alarm"}});
    let start: StartSession = from_value(body).unwrap();
    assert_eq!(start.reason, "r");
    assert_eq!(start.initial_text.as_deref(), Some("t"));
    assert!(start.listen);
    assert_eq!(start.context.unwrap()["kind"], "alarm");
    assert_eq!(start.when_active, WhenActive::Deliver);
}

#[test]
fn start_session_context_at_8_kib_decodes() {
    // JSON counts UTF-8 bytes and quotes/escaping, including the braces and key.
    let context = json!({"text":format!("{}a\"", "é".repeat(4089))});
    assert_eq!(context.to_string().len(), 8192);
    let start: StartSession = from_value(json!({"reason":"r","context":context})).unwrap();
    assert_eq!(Value::Object(start.context.unwrap()), context);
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
        assert_start_refused(json!({"reason":"r","context":context}), "context");
    }
}

#[test]
fn start_session_when_active_refuse_decodes() {
    let start: StartSession = from_value(json!({"reason":"r","whenActive":"REFUSE"})).unwrap();
    assert_eq!(start.when_active, WhenActive::Refuse);
    assert_start_refused(json!({"reason":"r","whenActive":"refuse"}), "refuse");
}

#[test]
fn start_session_unknown_key_refused() {
    assert_start_refused(json!({"reason":"r","foo":1}), "foo");
}

fn assert_start_refused(body: Value, expected: &str) {
    let result = from_value::<StartSession>(body);
    assert!(
        matches!(&result, Err(error) if error.to_string().contains(expected)),
        "expected start-session refusal containing {expected:?}, got {:?}",
        result.err()
    );
}

#[test]
fn start_reply_serializes_delivery() {
    for (reply, delivery, token, expected) in [
        (
            StartSessionReply::admitted("s1", AssistantState::Thinking),
            Delivery::Started,
            "request-1",
            "STARTED",
        ),
        (
            StartSessionReply::delivered("s1", AssistantState::Thinking),
            Delivery::Delivered,
            "request-2",
            "DELIVERED",
        ),
    ] {
        assert_eq!(reply.delivery, delivery);
        let payload = json!({"sessionId":"s1","state":"THINKING","delivery":expected});
        assert_eq!(to_value(&reply).unwrap(), payload);
        let report = Report::reply(token, Reply::StartSession(reply));
        let message = to_value(wire::message("synthetic-device", &report)).unwrap();
        assert_eq!(message["context"]["correlationToken"], token);
        assert_eq!(message["payload"], payload);
    }
}

fn reminders_round_trip<T: DeserializeOwned + Serialize>(body: &Value) -> serde_json::Result<T> {
    let decoded = T::deserialize(body)?;
    assert_eq!(&to_value(&decoded)?, body);
    Ok(decoded)
}

const REMINDER_DUE_DATE: &str = "2027-01-16T07:00:00.123-08:00"; // lint-rules: allow-literal inert RFC3339 reminder serde fixture

fn reminder() -> Value {
    json!({
        "reminderId":"reminder-1","listId":"list-1","title":"Water plants","notes":"Use the small can",
        "completed":false,"revision":"rev-1","dueDate":REMINDER_DUE_DATE,
        "timeZone":"America/Los_Angeles","allDay":false,
    })
}

#[test]
fn reminders_create_round_trips() -> serde_json::Result<()> {
    let create = reminders_round_trip::<CreateReminder>(&json!({
        "listId":"list-1","title":"Water plants","notes":"Use the small can",
        "dueDate":REMINDER_DUE_DATE,"timeZone":"America/Los_Angeles","allDay":false,
    }))?;
    assert_eq!(create.due_date.as_deref(), Some(REMINDER_DUE_DATE));
    let response = reminders_round_trip::<CreateReminderResponse>(&json!({"reminder":reminder()}))?;
    assert_eq!(response.reminder.revision.as_deref(), Some("rev-1"));
    Ok(())
}

#[test]
fn reminders_list_round_trips() -> serde_json::Result<()> {
    let list = reminders_round_trip::<ListReminders>(&json!({
        "listId":"list-1","includeCompleted":true,"cursor":"first-page","maxResults":7,
    }))?;
    assert!(list.includes_completed());
    let response = reminders_round_trip::<ListRemindersResponse>(&json!({
        "reminderLists":[{"listId":"list-1","title":"Home","providerField":7}],
        "reminders":[reminder()],"nextCursor":"next-page",
    }))?;
    assert_eq!(response.next_cursor.as_deref(), Some("next-page"));
    Ok(())
}

#[test]
fn reminders_update_round_trips() -> serde_json::Result<()> {
    let update = reminders_round_trip::<UpdateReminder>(&json!({
        "reminderId":"reminder-1","revision":"rev-1","title":"Water plants","notes":"",
        "completed":true,"clearDueDate":true,
    }))?;
    assert_eq!(update.revision, "rev-1");
    let mut updated = reminder();
    updated["completed"] = json!(true);
    updated["revision"] = json!("rev-2");
    let response = reminders_round_trip::<UpdateReminderResponse>(&json!({"reminder":updated}))?;
    assert_eq!(response.reminder.revision.as_deref(), Some("rev-2"));
    Ok(())
}

#[test]
fn reminders_delete_round_trips() -> serde_json::Result<()> {
    let delete = reminders_round_trip::<DeleteReminder>(&json!({"reminderId":"reminder-1","revision":"rev-2"}))?;
    assert_eq!(delete.reminder_id, "reminder-1");
    reminders_round_trip::<DeleteReminderResponse>(&json!({}))?;
    Ok(())
}

#[test]
fn reminders_names_build_canonical_message_headers() {
    for (actual, expected) in [
        (CREATE_REMINDER, "create-reminder"),
        (CREATE_REMINDER_RESPONSE, "create-reminder-response"),
        (LIST_REMINDERS, "list-reminders"),
        (LIST_REMINDERS_RESPONSE, "list-reminders-response"),
        (UPDATE_REMINDER, "update-reminder"),
        (UPDATE_REMINDER_RESPONSE, "update-reminder-response"),
        (DELETE_REMINDER, "delete-reminder"),
        (DELETE_REMINDER_RESPONSE, "delete-reminder-response"),
    ] {
        let message = wire::Message::new("synthetic-device", REMINDERS_PROVIDER, actual, None, json!({}));
        assert_eq!(
            to_value(&message.header).unwrap(),
            json!({"namespace":"port1/systems/zero/capability-interfaces/reminders-provider",
                "name":expected,"version":"1.0"})
        );
    }
}

#[test]
fn reminders_list_omission_and_page_limits_are_preserved() -> serde_json::Result<()> {
    let all_lists = reminders_round_trip::<ListReminders>(&json!({}))?;
    assert_eq!(all_lists.list_id, None);
    assert!(!all_lists.includes_completed());
    for limit in [1, 1000] {
        let list = reminders_round_trip::<ListReminders>(&json!({"maxResults":limit,"includeCompleted":false}))?;
        assert_eq!(list.max_results, Some(limit));
        assert!(!list.includes_completed());
    }
    Ok(())
}

#[test]
fn reminders_reject_schema_invalid_payloads() {
    assert!(from_value::<DeleteReminder>(json!({"reminderId":"reminder-1"})).is_err());
    assert!(from_value::<DeleteReminder>(json!({"reminderId":"reminder-1","revision":""})).is_err());
    for max in [0, 1001] {
        assert!(from_value::<ListReminders>(json!({"maxResults":max})).is_err());
    }
    assert!(from_value::<ListReminders>(json!({"listId":""})).is_err());
    assert!(from_value::<ListReminders>(json!({"cursor":null})).is_err());
    assert!(from_value::<ListReminders>(json!({"extra":true})).is_err());
    assert!(from_value::<CreateReminder>(json!({"listId":"list-1","title":""})).is_err());
    assert!(from_value::<UpdateReminder>(json!({"reminderId":"reminder-1","revision":"1","title":""})).is_err());
    assert!(from_value::<CreateReminderResponse>(json!({})).is_err());
    assert!(from_value::<ListRemindersResponse>(json!({"reminderLists":[]})).is_err());
    for body in [json!([]), Value::Null, json!({"deleted":true})] {
        assert!(from_value::<DeleteReminderResponse>(body).is_err());
    }
}
