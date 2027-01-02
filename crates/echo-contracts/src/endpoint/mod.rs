//! Port OS Echo endpoint install and message vocabulary: the Echo is a generic
//! Port OS Device route (contract 2026-12-05).
//!
//! Commands arrive from the device gateway as [`Frame`]s. The bridge decides
//! each answer and each state change as one [`Report`]; [`wire::message`]
//! turns it into the one generic route message posted to `POST /messages`.

use serde::{Deserialize, Serialize};

pub use portos_types::endpoint::{
    CAPABILITY_PREFIX, DeviceIdentity, ENDPOINT_SCOPES, Frame, FrameContext, FrameHeader, GetSnapshot, InstallResult,
    MAX_SNAPSHOT_BYTES, REPORT_STATE, RoutePage, RouteRecord, SnapshotFormat, SnapshotReply, VERSION,
};

pub mod capability;
pub mod configuration;
pub mod media;
pub mod screen;
pub mod wire;
/// The assistant-session interface and the assistant state are Port OS's.
pub use portos_session::{
    AssistantState, Delivery, EndSession, EndSessionReply, EndedReason, MAX_SESSION_ID, SessionEnded, SessionOrigin,
    StartSession, StartSessionReply, WhenActive,
};
/// The reminders-provider messages are Port OS's.
pub use portos_types::endpoint::reminders;

/// The `pluginId` of the Port OS Device plugin, used by the pairing exchange.
pub const ECHO_PLUGIN_ID: &str = "port1/systems/zero/plugins/ba3ab3a3-c7ea-4eaa-90a7-4ecd28fe856f";
/// The `pluginId` of the retired echo-show plugin: an installation made for it
/// is backed up and paired again.
pub const RETIRED_PLUGIN_ID: &str = "port1/systems/zero/plugins/15badf8f-fe9b-4bf0-be33-2d7eb287f89f";
/// The model the device identity and route declaration name.
pub const ECHO_MODEL: &str = "Echo Show";

#[derive(Deserialize)]
pub struct SetVolume {
    pub volume: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdjustVolume {
    pub volume_delta: f64,
}

#[derive(Deserialize)]
pub struct SetOutputMute {
    pub mute: bool,
}

/// What the bridge says, before [`wire::message`] encodes it: a command's
/// answer (`request_id` with a reply or state), a state change, or an event.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sampled_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker: Option<SpeakerReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playback: Option<media::Playback>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assistant: Option<AssistantReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub reply: Option<Reply>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_ended: Option<SessionEnded>,
    /// The face shown now: a `show-expression` answer, or `NEUTRAL` when a face times out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expression: Option<screen::ExpressionState>,
}

impl Report {
    /// One reply to the command whose header id is `request_id`.
    #[must_use]
    pub fn reply(request_id: &str, reply: Reply) -> Self {
        Self {
            request_id: Some(request_id.into()),
            reply: Some(reply),
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct SpeakerReport {
    pub volume: u8,
    pub muted: bool,
}

/// Session id and origin appear only with an active state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantReport {
    pub state: AssistantState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<SessionOrigin>,
}

impl AssistantReport {
    #[must_use]
    pub fn new(state: AssistantState, session: Option<(&str, SessionOrigin)>) -> Self {
        let session = session.filter(|_| state.active());
        Self {
            state,
            session_id: session.map(|(id, _)| id.into()),
            origin: session.map(|(_, origin)| origin),
        }
    }
}

/// At most one reply per report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Reply {
    Instructions(Box<configuration::Instructions>),
    Configuration(Box<configuration::Configuration>),
    Snapshot(SnapshotReply),
    StartSession(StartSessionReply),
    EndSession(EndSessionReply),
    /// Every `generative-ui` surface command's answer, boxed to keep a
    /// refusal small.
    Surface(Box<screen::Surface>),
    /// The `get-components` answer, boxed to keep a refusal small.
    Components(Box<screen::Components>),
    Reminders(Box<reminders::Reply>),
    Error(ErrorReply),
}

impl Reply {
    /// A reason-code refusal; its dispatch message is the code's fixed text in
    /// [`wire::ERRORS`].
    #[must_use]
    pub fn refused(code: &'static str) -> Self {
        Self::Error(ErrorReply {
            code,
            session_id: None,
            origin: None,
            field: None,
            reason: None,
        })
    }

    /// `INVALID_REQUEST`, naming the body's offending part as a JSON Pointer
    /// when one is known and at most [`screen::MAX_FIELD`] characters.
    #[must_use]
    pub fn invalid(field: Option<String>) -> Self {
        Self::Error(ErrorReply {
            code: "INVALID_REQUEST",
            session_id: None,
            origin: None,
            field: field.filter(|field| field.starts_with('/') && field.chars().count() <= screen::MAX_FIELD),
            reason: None,
        })
    }

    /// [`Reply::invalid`] with what is wrong there, cut to [`screen::MAX_REASON`]
    /// characters. The reason names keys, component ids and names, and expected
    /// types, never the content the body shows.
    #[must_use]
    pub fn invalid_because(field: Option<String>, reason: &str) -> Self {
        let mut reply = Self::invalid(field);
        if let Self::Error(error) = &mut reply {
            let reason: String = reason.trim().chars().take(screen::MAX_REASON).collect();
            error.reason = Some(reason).filter(|reason| !reason.is_empty());
        }
        reply
    }

    /// The endpoint is busy with the named session.
    #[must_use]
    pub fn busy(session_id: &str, origin: SessionOrigin) -> Self {
        Self::Error(ErrorReply {
            code: "BUSY",
            session_id: Some(session_id.into()),
            origin: Some(origin),
            field: None,
            reason: None,
        })
    }

    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Error(error) => error.code,
            _ => "OK",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorReply {
    pub code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<SessionOrigin>,
    /// A JSON Pointer into the command body, for `INVALID_REQUEST` only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// What is wrong there, for `INVALID_REQUEST` only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl ErrorReply {
    /// The dispatch error's specific message, if any: the active session id and
    /// origin of a `BUSY`, the field pointer and the reason of an
    /// `INVALID_REQUEST`. Never the content the body shows; without one the
    /// code's fixed text in [`wire::ERRORS`] is sent.
    #[must_use]
    pub fn message(&self) -> Option<String> {
        if let (Some(id), Some(origin)) = (&self.session_id, self.origin) {
            return Some(format!("sessionId={id} origin={}", origin.wire()));
        }
        match (&self.field, &self.reason) {
            (Some(field), Some(reason)) => Some(format!("{field}: {reason}")),
            (field, reason) => field.clone().or_else(|| reason.clone()),
        }
    }
}

/// The Port OS Device pairing request: the shared install with the published
/// plugin id and this bridge's device identity.
#[derive(Serialize)]
#[serde(transparent)]
pub struct InstallRequest<'a>(portos_types::endpoint::InstallRequest<'a, DeviceIdentity<'a>>);

impl<'a> InstallRequest<'a> {
    /// Build an install or a rename (renewal) of the supplied installation.
    #[must_use]
    pub fn new(device_id: &'a str, device_name: &'a str, auth_link_id: Option<&'a str>) -> Self {
        let identity = DeviceIdentity {
            device_id,
            device_name,
            model: ECHO_MODEL,
        };
        Self(portos_types::endpoint::InstallRequest::new(
            ECHO_PLUGIN_ID,
            identity,
            auth_link_id,
        ))
    }

    #[must_use]
    pub fn auth_link_id(&self) -> Option<&str> {
        self.0.auth_link_id()
    }

    /// The shared request this wraps.
    #[must_use]
    pub fn shared(&self) -> &portos_types::endpoint::InstallRequest<'a, DeviceIdentity<'a>> {
        &self.0
    }
}
