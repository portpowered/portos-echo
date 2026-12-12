//! The timed subset of the Port OS reminders interface, backed by the timer owner.
use super::{Timers, timer_tool::absolute};
use echo_contracts::endpoint::{FrameHeader, Reply, capability::REMINDERS_PROVIDER, reminders as wire};
use echo_svc_cron::{CronError, Entry, EntryView, Kind, Scope, WakeId};
use jiff::Timestamp;
use serde::de::DeserializeOwned;
use serde_json::Value;

const LIST_ID: &str = "echo";

#[must_use]
pub fn name(header: &FrameHeader) -> Option<&str> {
    let name = header.name.as_str();
    (header.interface() == Some(REMINDERS_PROVIDER)
        && matches!(
            name,
            wire::LIST_REMINDERS | wire::CREATE_REMINDER | wire::UPDATE_REMINDER | wire::DELETE_REMINDER
        ))
    .then_some(name)
}

#[must_use]
pub fn reply(timers: Option<&Timers>, name: &str, body: Value) -> Reply {
    match dispatch(timers, name, body) {
        Ok(reply) => Reply::Reminders(Box::new(reply)),
        Err(code) => Reply::refused(code),
    }
}

type Outcome<T> = Result<T, &'static str>;

fn dispatch(timers: Option<&Timers>, name: &str, body: Value) -> Outcome<wire::Reply> {
    let timers = timers.ok_or("NOT_READY")?;
    match name {
        wire::LIST_REMINDERS => list(timers, &decode(body)?).map(wire::Reply::List),
        wire::CREATE_REMINDER => create(timers, decode(body)?).map(wire::Reply::Created),
        wire::UPDATE_REMINDER => update(timers, decode(body)?).map(wire::Reply::Updated),
        wire::DELETE_REMINDER => delete(timers, decode(body)?).map(wire::Reply::Deleted),
        _ => Err("UNSUPPORTED_COMMAND"),
    }
}

fn decode<T: DeserializeOwned>(body: Value) -> Outcome<T> {
    if !body.is_object() {
        return Err("INVALID_REQUEST");
    }
    serde_json::from_value(body).map_err(|_| "INVALID_REQUEST")
}

fn list(timers: &Timers, request: &wire::ListReminders) -> Outcome<wire::ListRemindersResponse> {
    if request.list_id.as_deref().is_some_and(|id| id != LIST_ID) {
        return Err("NOT_FOUND");
    }
    let after = request.cursor.as_deref().map(cursor).transpose()?;
    let limit = request.max_results.map_or(usize::MAX, usize::from);
    let entries = timers
        .change(|cron, _| Ok(cron.list()))
        .map_err(|error| refusal(&error))?;
    let mut entries = entries
        .into_iter()
        .filter(|entry| entry.scope == Scope::Durable)
        .filter(|entry| after.is_none_or(|(due, id)| (entry.next, entry.id.0.as_str()) > (due, id)));
    let page: Vec<_> = entries.by_ref().take(limit).collect();
    let next_cursor = entries
        .next()
        .and_then(|_| page.last().map(|entry| format!("{}/{}", entry.next, entry.id.0)));
    Ok(wire::ListRemindersResponse {
        reminder_lists: vec![wire::ReminderList {
            list_id: LIST_ID.into(),
            title: Some("Echo".into()),
            extra: serde_json::Map::new(),
        }],
        reminders: page.into_iter().map(project).collect(),
        next_cursor,
    })
}

fn cursor(value: &str) -> Outcome<(Timestamp, &str)> {
    let (due, id) = value.split_once('/').ok_or("INVALID_REQUEST")?;
    positive_integer(id.strip_prefix("w_").ok_or("INVALID_REQUEST")?)?;
    Ok((deadline(due)?, id))
}

fn create(timers: &Timers, request: wire::CreateReminder) -> Outcome<wire::CreateReminderResponse> {
    if request.list_id != LIST_ID {
        return Err("NOT_FOUND");
    }
    if request.all_day == Some(true) || request.time_zone.is_some() {
        return Err("NOT_SUPPORTED");
    }
    let due = deadline(request.due_date.as_deref().ok_or("NOT_SUPPORTED")?)?;
    let title = request.title;
    let prompt = request.notes.unwrap_or_else(|| format!("Timer \"{title}\" is done."));
    let id = timers
        .change(|cron, now| {
            cron.arm(
                Entry {
                    kind: Kind::At(due),
                    scope: Scope::Durable,
                    prompt: prompt.clone(),
                    params: None,
                    label: Some(title.clone()),
                },
                now,
            )
        })
        .map_err(|error| refusal(&error))?;
    Ok(wire::CreateReminderResponse {
        reminder: reminder(id, title, prompt, due, 1),
    })
}

fn update(timers: &Timers, request: wire::UpdateReminder) -> Outcome<wire::UpdateReminderResponse> {
    if request.title.is_some()
        || request.completed.is_some()
        || request.time_zone.is_some()
        || request.all_day.is_some()
        || request.clear_due_date == Some(true)
    {
        return Err("NOT_SUPPORTED");
    }
    let revision = positive_integer(&request.revision)?;
    let due = request.due_date.as_deref().map(deadline).transpose()?;
    if due.is_none() && request.notes.is_none() {
        return Err("INVALID_REQUEST");
    }
    let id = WakeId(request.reminder_id);
    let entry = timers
        .modify(|schedule, now, _| {
            if schedule.claimed_timers.contains_key(&id) {
                return Err(CronError::Unavailable);
            }
            schedule
                .cron
                .reschedule(&id, revision, due.map(|due| due.max(now)), request.notes)
        })
        .map_err(|error| refusal(&error))?;
    Ok(wire::UpdateReminderResponse {
        reminder: project(entry),
    })
}

fn delete(timers: &Timers, request: wire::DeleteReminder) -> Outcome<wire::DeleteReminderResponse> {
    let revision = positive_integer(&request.revision)?;
    let removed = timers
        .change(|cron, _| cron.try_cancel(&WakeId(request.reminder_id), Some(revision)))
        .map_err(|error| refusal(&error))?;
    if !removed {
        return Err("NOT_FOUND");
    }
    Ok(wire::DeleteReminderResponse {})
}

fn deadline(value: &str) -> Outcome<Timestamp> {
    absolute(value).ok_or("INVALID_REQUEST")
}

fn positive_integer(value: &str) -> Outcome<u64> {
    value
        .parse::<u64>()
        .ok()
        .filter(|id| *id > 0 && id.to_string() == value)
        .ok_or("INVALID_REQUEST")
}

fn refusal(error: &CronError) -> &'static str {
    match error {
        CronError::Stale => "STALE_REVISION",
        CronError::Unavailable => "NOT_FOUND",
        CronError::InPast => "INVALID_REQUEST",
        _ => "NOT_READY",
    }
}

fn project(entry: EntryView) -> wire::Reminder {
    reminder(
        entry.id,
        entry.label.unwrap_or_default(),
        entry.prompt,
        entry.next,
        entry.revision,
    )
}

fn reminder(id: WakeId, title: String, prompt: String, due: Timestamp, revision: u64) -> wire::Reminder {
    wire::Reminder {
        reminder_id: id.0,
        list_id: LIST_ID.into(),
        title,
        completed: false,
        notes: Some(prompt),
        due_date: Some(due.to_string()),
        time_zone: None,
        all_day: None,
        revision: Some(revision.to_string()),
    }
}

/// A timer owner in UTC whose clock reads `at` now.
#[cfg(any(test, feature = "fake"))]
#[must_use]
pub fn test_timers(private: &std::path::Path, trace: &crate::bridge_trace::Trace, at: Timestamp) -> Timers {
    let clock = (std::time::SystemTime::from(at), tokio::time::Instant::now());
    Timers::open(
        private,
        trace,
        echo_svc_cron::Limits::default(),
        jiff::tz::TimeZone::UTC,
        Some(clock),
        std::time::Duration::from_mins(30),
        super::condition::Conditions::default(),
    )
}

/// Arm `entry` directly in the store, as a voice or runner tool would.
///
/// # Errors
/// The store is unavailable or refuses the entry.
#[cfg(any(test, feature = "fake"))]
pub fn arm_test_entry(timers: &Timers, entry: Entry) -> Result<WakeId, CronError> {
    timers.change(|cron, now| cron.arm(entry, now))
}
