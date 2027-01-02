//! Answer this Echo's commands. `portos-device` has already decoded each
//! frame, checked its `deviceId` and dropped repeats.
//!
//! A frame's `header.id` is the command id; every command is answered by one
//! report whose `requestId` is that id, sent as one message correlated by it
//! (`wire::message`). A speaker command's ack is an attribute report of the
//! resulting `speaker` state, or an `error-dispatch` instead. A screen command
//! (`generative-ui`, `facial-expression`, `media-player`) is answered by `super::screen`.
pub(super) use crate::bridge_wake::admission::reminder_owner;

use super::{screen::ScreenCommands, settings_service::remote, snapshot::Camera};
use crate::{bridge_trace::Trace, bridge_wake::cron::reminders};
use echo_contracts::endpoint::{
    EndSession, FrameHeader, Reply, Report, StartSession,
    capability::{ASSISTANT_SESSION, CONNECTIVITY, REMINDERS_PROVIDER, RouteInterface, SNAPSHOT, SPEAKER},
};
use portos_device::Command;
use serde_json::{Value, json};
use tokio::time::Instant;

pub(super) enum Prepared<T> {
    Reply(T),
    Snapshot(Snapshot<T>),
    /// A speaker ack, traced with its delivery; `code` is `OK` or the refusal.
    Speaker {
        body: T,
        code: &'static str,
    },
}

/// A captured snapshot's reply and the two refusals that may replace it. The
/// capture had this board's window from `received`; the upload has its own
/// budget (`transport/uplink.rs`).
pub(super) struct Snapshot<T> {
    pub(super) body: T,
    pub(super) timeout: T,
    pub(super) busy: T,
    pub(super) fence: super::snapshot::MediaFence,
    pub(super) received: Instant,
}

/// Every interface this Echo declares, with its configuration, for the
/// route declaration (`transport::declaration`); never in a state report.
///
/// Port OS refuses the whole declaration (400) when one interface is outside
/// the Port OS Device plugin's `device` profile, so only those are declared.
pub(super) async fn capabilities(screen: &ScreenCommands, settings: Option<&remote::Port>) -> Vec<RouteInterface> {
    let screen = screen.capabilities().await;
    [SPEAKER, SNAPSHOT, ASSISTANT_SESSION]
        .into_iter()
        .map(|interface| RouteInterface::new(interface, None))
        .chain(screen)
        .chain([REMINDERS_PROVIDER, CONNECTIVITY].map(|interface| RouteInterface::new(interface, None)))
        .chain(settings.and_then(remote::Port::interface))
        .collect()
}

/// Prepare the command's one report.
pub(super) async fn reply<T>(
    command: Command,
    camera: &Camera,
    screen: &ScreenCommands,
    trace: Option<&Trace>,
    prepare: impl Fn(Report) -> T,
) -> Prepared<T> {
    let Command {
        header,
        body,
        received,
        lease,
        ..
    } = command;
    let name = audit_name(&header);
    match (header.interface(), header.name.as_str()) {
        (Some("speaker"), "set-volume" | "adjust-volume" | "set-mute") => {
            let (report, code) = speaker(&header, body, received, trace).await;
            audit(trace, name, code, received);
            Prepared::Speaker {
                body: prepare(report),
                code,
            }
        }
        (Some("snapshot"), "get-snapshot") => {
            let fence = super::snapshot::MediaFence::new(trace);
            let prepared = camera
                .reply(body, received, trace, |snapshot, sampled_at_ms| {
                    let mut report = Report::reply(&header.id, Reply::Snapshot(snapshot));
                    report.sampled_at_ms = Some(sampled_at_ms);
                    prepare(report)
                })
                .await;
            match prepared.and_then(|body| Ok((body, fence?))) {
                Ok((body, fence)) => Prepared::Snapshot(Snapshot {
                    body,
                    timeout: prepare(Report::reply(&header.id, refusal("TIMEOUT"))),
                    busy: prepare(Report::reply(&header.id, refusal("CAMERA_BUSY"))),
                    fence,
                    received,
                }),
                Err(reply) => {
                    audit(trace, name, reply.code(), received);
                    Prepared::Reply(prepare(Report::reply(&header.id, reply)))
                }
            }
        }
        _ => {
            let (report, code) = if let Some(command) = ScreenCommands::name(&header) {
                screen.reply(command, body, &header.id).await
            } else {
                let reply = correlate(&header, body, received, lease, trace).await;
                let code = reply.code();
                (Report::reply(&header.id, reply), code)
            };
            audit(trace, name, code, received);
            Prepared::Reply(prepare(report))
        }
    }
}

/// Apply a speaker command; its ack carries `requestId` and either the
/// resulting `speaker` state (an attribute report) or an `error`.
async fn speaker(
    header: &FrameHeader,
    body: Value,
    received: Instant,
    trace: Option<&Trace>,
) -> (Report, &'static str) {
    let outcome = super::speaker::command(&header.name, body, received).await;
    if let super::speaker::Outcome::Dropped(reason) = outcome {
        super::note(trace, "endpoint.speaker_dropped", json!({ "reason": reason }));
    }
    let super::speaker::Outcome::Applied(speaker) = outcome else {
        let code = outcome.refusal().unwrap_or("NOT_READY");
        return (Report::reply(&header.id, refusal(code)), code);
    };
    let report = Report {
        sampled_at_ms: super::transport::wall_ms(),
        speaker: Some(speaker),
        request_id: Some(header.id.clone()),
        ..Report::default()
    };
    (report, "OK")
}

fn audit_name(header: &FrameHeader) -> &str {
    match (header.interface(), header.name.as_str()) {
        (Some("assistant-session"), "start-session" | "end-session")
        | (Some("speaker"), "set-volume" | "adjust-volume" | "set-mute")
        | (Some("snapshot"), "get-snapshot") => &header.name,
        _ => reminders::name(header)
            .or_else(|| ScreenCommands::name(header))
            .unwrap_or("unsupported"),
    }
}

pub(super) fn audit(trace: Option<&Trace>, name: &str, code: &str, received: Instant) {
    if let Some(trace) = trace {
        let duration_ms = u64::try_from(received.elapsed().as_millis()).unwrap_or(u64::MAX);
        let _ = trace.clone().record(
            "endpoint.command",
            None,
            json!({ "name": name, "code": code, "duration_ms": duration_ms }),
        );
    }
}

async fn correlate(
    header: &FrameHeader,
    body: Value,
    received: Instant,
    lease: tokio::sync::watch::Receiver<()>,
    trace: Option<&Trace>,
) -> Reply {
    if let Some(name) = reminders::name(header) {
        return reminders::reply(reminder_owner::current().as_ref(), name, body);
    }
    match (header.interface(), header.name.as_str()) {
        (Some("assistant-session"), "start-session") if body.is_object() => {
            let Ok(start) = serde_json::from_value::<StartSession>(body) else {
                return invalid();
            };
            if let Some(voice) = super::voice::Voice::current() {
                voice.start(start, received, lease, trace).await
            } else {
                super::voice::unavailable()
            }
        }
        (Some("assistant-session"), "end-session") if body.is_object() => {
            let Ok(end) = serde_json::from_value::<EndSession>(body) else {
                return invalid();
            };
            if !end.valid() {
                return invalid();
            }
            if let Some(voice) = super::voice::Voice::current() {
                voice.end(&end.session_id, received).await
            } else {
                super::voice::not_found()
            }
        }
        (Some("assistant-session"), "start-session" | "end-session") => invalid(),
        _ => refusal("UNSUPPORTED_COMMAND"),
    }
}

/// A reason-code refusal; Port OS writes the message.
#[must_use]
pub fn refusal(code: &'static str) -> Reply {
    Reply::refused(code)
}

pub(super) fn invalid() -> Reply {
    refusal("INVALID_REQUEST")
}
