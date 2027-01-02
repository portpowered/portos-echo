//! The Echo as a generic Port OS Device route: every message it posts to
//! `POST /messages` is `{header, target: {type: ROUTE, value: route}, context?,
//! payload}`. A reply carries `context.correlationToken` (the command's
//! `header.id`); state and events carry none.
//!
//! [`message`] turns the bridge's one [`Report`] into its one message, and
//! [`ERRORS`] is the one table from the bridge's reason codes to Port OS's
//! dispatch errors. [`declaration`] builds the `route-discovery-report`.

use super::{
    AssistantReport, CAPABILITY_PREFIX, Reply, Report, SnapshotReply, SpeakerReport, VERSION,
    capability::{ASSISTANT_SESSION, REMINDERS_PROVIDER, RouteInterface, SNAPSHOT, SPEAKER},
    reminders,
    screen::{ExpressionState, FACIAL_EXPRESSION, GENERATIVE_UI},
};
use serde::Serialize;
use serde_json::{Map, Value, json};

pub const CONTROL_ROUTES_PROVIDER: &str = "control-routes-provider";
pub const ATTRIBUTE_REPORT: &str = "attribute-report";
pub const ERROR_DISPATCH: &str = "error-dispatch";
pub const ROUTE_DISCOVERY: &str = "route-discovery";
pub const ROUTE_DISCOVERY_REPORT: &str = "route-discovery-report";
pub const SESSION_ENDED: &str = "session-ended";
/// The route's profile in the Port OS Device plugin: the generic `device`
/// profile, an upper bound that allows every interface and type the plugin
/// knows and implies none. A websocket plugin endpoint has no default
/// capabilities; the declared interfaces say what it answers.
pub const PLUGIN_PROFILE_ID: &str = "device";
/// The route's type; the display is a capability, not a type.
pub const ONTOLOGICAL_TYPES: [&str; 1] = ["VOICE_ASSISTANT"];
pub const MANUFACTURER: &str = "Amazon";
/// Port OS refuses a larger route declaration.
pub const MAX_DECLARATION_BYTES: usize = 65_536;

/// Each reason code as Port OS's dispatch error `(code, type, family, message)`.
/// Port OS rejects a dispatch error without a non-empty `message` as an
/// invalid provider response, so every code carries a fixed one; it never
/// holds user content. A code missing here is reported as [`UNKNOWN_ERROR`].
pub const ERRORS: [(&str, &str, &str, &str); 15] = [
    (
        "STALE_CONFIGURATION",
        "INVALID_VALUE",
        "REQUEST_INVALID",
        "The assistant settings have changed. Read the latest revision and retry.",
    ),
    (
        "BUSY",
        "ENDPOINT_BUSY",
        "ENDPOINT_STATE_CONFLICT",
        "The Echo is busy with another session; try again when it ends.",
    ),
    (
        "CAMERA_BUSY",
        "ENDPOINT_BUSY",
        "ENDPOINT_STATE_CONFLICT",
        "The Echo's camera is busy; try again shortly.",
    ),
    (
        "MUTED",
        "NOT_SUPPORTED_IN_CURRENT_MODE",
        "ENDPOINT_STATE_CONFLICT",
        "The Echo's microphone is muted; unmute it and try again.",
    ),
    (
        "DISABLED",
        "NOT_SUPPORTED_IN_CURRENT_MODE",
        "ENDPOINT_STATE_CONFLICT",
        "The Echo's voice assistant is turned off; turn it on in Settings.",
    ),
    (
        "SHUTTERED",
        "NOT_SUPPORTED_IN_CURRENT_MODE",
        "ENDPOINT_STATE_CONFLICT",
        "The Echo's camera shutter is closed; open it and try again.",
    ),
    (
        // The board's mute button also cuts its camera (docs/devices.md).
        "CAMERA_MUTED",
        "NOT_SUPPORTED_IN_CURRENT_MODE",
        "ENDPOINT_STATE_CONFLICT",
        "The Echo is muted; unmute it to use the camera.",
    ),
    (
        "NOT_READY",
        "PROVIDER_SERVICE_UNAVAILABLE",
        "PROVIDER_UNAVAILABLE",
        "The Echo is not ready for this command; try again shortly.",
    ),
    (
        "INVALID_REQUEST",
        "INVALID_VALUE",
        "REQUEST_INVALID",
        "The command body is invalid; fix the request.",
    ),
    (
        reminders::STALE_REVISION,
        "INVALID_VALUE",
        "REQUEST_INVALID",
        "The reminder has changed. Refresh it and retry.",
    ),
    (
        "NOT_FOUND",
        "ENDPOINT_UNREACHABLE",
        "ENDPOINT_NOT_FOUND",
        "The Echo has no such target; refresh and retry.",
    ),
    (
        "NOT_SUPPORTED",
        "INVALID_DIRECTIVE",
        "REQUEST_INVALID",
        "The Echo does not support this request.",
    ),
    (
        "UNSUPPORTED_COMMAND",
        "INVALID_DIRECTIVE",
        "REQUEST_INVALID",
        "The Echo does not support this command.",
    ),
    (
        "TIMEOUT",
        "PROVIDER_TIMEOUT",
        "PROVIDER_TIMEOUT",
        "The Echo did not answer in time; try again.",
    ),
    (
        "CAMERA_ERROR",
        "PROVIDER_INTERNAL_ERROR",
        "PROVIDER_BAD_RESPONSE",
        "The Echo's camera failed; try again or check the device.",
    ),
];
/// The dispatch error `(type, family, message)` of a code missing from [`ERRORS`].
pub const UNKNOWN_ERROR: (&str, &str, &str) = (
    "PROVIDER_INTERNAL_ERROR",
    "PROVIDER_BAD_RESPONSE",
    "The Echo could not handle the command; report the issue.",
);

/// One generic route message.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Message {
    pub header: Header,
    pub target: Target,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<Context>,
    pub payload: Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Header {
    pub namespace: String,
    pub name: &'static str,
    pub version: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Target {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Context {
    pub correlation_token: String,
}

impl Message {
    /// `name` in `interface` for `route`, answering `correlation` if any.
    #[must_use]
    pub fn new(route: &str, interface: &str, name: &'static str, correlation: Option<&str>, payload: Value) -> Self {
        Self {
            header: Header {
                namespace: format!("{CAPABILITY_PREFIX}{interface}"),
                name,
                version: VERSION,
            },
            target: Target {
                kind: "ROUTE",
                value: route.into(),
            },
            context: correlation.map(|token| Context {
                correlation_token: token.into(),
            }),
            payload,
        }
    }

    #[must_use]
    pub fn encode(&self) -> Option<Vec<u8>> {
        serde_json::to_vec(self).ok()
    }
}

/// The one message for a report: a reply's declared response (or
/// `error-dispatch`), a `session-ended` event, or an `attribute-report` of
/// the state it carries (a speaker or face command's answer is that report,
/// correlated).
#[must_use]
pub fn message(route: &str, report: &Report) -> Message {
    let token = report.request_id.as_deref();
    let sampled = report.sampled_at_ms.and_then(rfc3339);
    if let Some(reply) = &report.reply {
        return reply_message(route, token, reply, sampled.as_deref());
    }
    match &report.session_ended {
        Some(ended) if token.is_none() => Message::new(route, ASSISTANT_SESSION, SESSION_ENDED, None, json!(ended)),
        _ => Message::new(
            route,
            CONTROL_ROUTES_PROVIDER,
            ATTRIBUTE_REPORT,
            token,
            json!({ "items": [item(route, report, sampled.as_deref())] }),
        ),
    }
}

fn reply_message(route: &str, token: Option<&str>, reply: &Reply, sampled: Option<&str>) -> Message {
    let (interface, name, payload) = match reply {
        Reply::Instructions(value) => (super::configuration::INTERFACE, "instructions", json!(value)),
        Reply::Configuration(value) => (super::configuration::INTERFACE, "configuration", json!(value)),
        Reply::Snapshot(snapshot) => (SNAPSHOT, "get-snapshot-response", snapshot_response(snapshot, sampled)),
        Reply::StartSession(start) => (ASSISTANT_SESSION, "start-session-response", json!(start)),
        Reply::EndSession(end) => (ASSISTANT_SESSION, "end-session-response", json!(end)),
        Reply::Surface(surface) => (GENERATIVE_UI, "get-surface-response", json!(surface)),
        Reply::Components(components) => (GENERATIVE_UI, "get-components-response", json!(components)),
        Reply::Reminders(reply) => {
            let (name, payload) = reminder_message(reply);
            (REMINDERS_PROVIDER, name, payload)
        }
        Reply::Error(error) => {
            let (kind, family, fixed) = dispatch(error.code);
            let message = error.message().unwrap_or_else(|| fixed.into());
            let body = json!({ "type": kind, "family": family, "code": error.code, "message": message });
            (CONTROL_ROUTES_PROVIDER, ERROR_DISPATCH, json!({ "error": body }))
        }
    };
    Message::new(route, interface, name, token, payload)
}

fn reminder_message(reply: &reminders::Reply) -> (&'static str, Value) {
    use reminders::Reply;

    match reply {
        Reply::List(payload) => (reminders::LIST_REMINDERS_RESPONSE, json!(payload)),
        Reply::Created(payload) => (reminders::CREATE_REMINDER_RESPONSE, json!(payload)),
        Reply::Updated(payload) => (reminders::UPDATE_REMINDER_RESPONSE, json!(payload)),
        Reply::Deleted(payload) => (reminders::DELETE_REMINDER_RESPONSE, json!(payload)),
    }
}

/// A reason code's dispatch error `(type, family, message)`.
#[must_use]
pub fn dispatch(code: &str) -> (&'static str, &'static str, &'static str) {
    ERRORS
        .iter()
        .find(|(known, ..)| *known == code)
        .map_or(UNKNOWN_ERROR, |(_, kind, family, message)| (*kind, *family, *message))
}

fn snapshot_response(snapshot: &SnapshotReply, sampled: Option<&str>) -> Value {
    let image = json!({
        "mimeType": "image/jpeg", "width": snapshot.width, "height": snapshot.height, "data": snapshot.data,
    });
    json!({ "image": image, "timeOfSample": sampled })
}

/// The route's attributes in this report, each `{namespace, name, version,
/// value: {value}, sampledAt?}`. Port OS refuses `unavailableAttributes` on
/// any report but a correlated read, so an attribute the Echo cannot observe
/// is left out: the session id and origin go only with an active session.
fn item(route: &str, report: &Report, sampled: Option<&str>) -> Value {
    let mut attributes = Vec::new();
    let mut push = |interface: &str, name: &str, value: Value| {
        let mut attribute = json!({
            "namespace": format!("{CAPABILITY_PREFIX}{interface}"), "name": name, "version": VERSION,
            "value": { "value": value },
        });
        if let Some(sampled) = sampled {
            attribute["sampledAt"] = json!(sampled);
        }
        attributes.push(attribute);
    };
    if let Some(SpeakerReport { volume, muted }) = report.speaker {
        push(SPEAKER, "volume", json!(volume));
        push(SPEAKER, "muted", json!(muted));
    }
    if let Some(AssistantReport {
        state,
        session_id,
        origin,
    }) = &report.assistant
    {
        push(ASSISTANT_SESSION, "state", json!(state));
        if let (Some(id), Some(origin)) = (session_id, origin) {
            push(ASSISTANT_SESSION, "session-id", json!(id));
            push(ASSISTANT_SESSION, "origin", json!(origin));
        }
    }
    if let Some(ExpressionState { value }) = report.expression {
        push(FACIAL_EXPRESSION, "expression", json!(value));
    }
    if let Some(playback) = &report.playback {
        let namespace = super::media::INTERFACE;
        push(namespace, "playback-state", json!(playback.state));
        let mut now = json!({
            "namespace": format!("{CAPABILITY_PREFIX}{namespace}"), "name": "now-playing",
            "version": VERSION, "value": playback.now_playing(),
        });
        if let Some(sample) = sampled {
            now["sampledAt"] = json!(sample);
        }
        attributes.push(now);
    }
    let mut item = Map::new();
    item.insert("associatedPluginRouteId".into(), json!(route));
    item.insert("attributes".into(), Value::Array(attributes));
    Value::Object(item)
}

/// Who this route is, for its declaration.
#[derive(Clone, Copy, Debug)]
pub struct RouteIdentity<'a> {
    pub device_id: &'a str,
    pub device_name: &'a str,
    pub model: &'a str,
}

/// The `route-discovery-report` declaring this one route and its interfaces.
#[must_use]
pub fn declaration(identity: RouteIdentity<'_>, interfaces: &[RouteInterface]) -> Message {
    let plain = |value: &str| json!({ "type": "PLAIN", "value": value });
    let route = json!({
        "associatedPluginRouteId": identity.device_id,
        "externalId": identity.device_id,
        "pluginProfileId": PLUGIN_PROFILE_ID,
        "name": plain(identity.device_name),
        "ontologicalTypes": ONTOLOGICAL_TYPES,
        "manufacturer": plain(MANUFACTURER),
        "model": plain(identity.model),
        "interfaces": interfaces,
    });
    Message::new(
        identity.device_id,
        ROUTE_DISCOVERY,
        ROUTE_DISCOVERY_REPORT,
        None,
        json!({ "routes": [route] }),
    )
}

/// A declaration Port OS takes: a valid route id, its interfaces inside their
/// bounds, at most 64 KiB in all.
#[must_use]
pub fn declaration_within_bounds(declaration: &Message, interfaces: &[RouteInterface]) -> bool {
    valid_route_id(&declaration.target.value)
        && super::capability::within_bounds(interfaces)
        && declaration
            .encode()
            .is_some_and(|bytes| bytes.len() <= MAX_DECLARATION_BYTES)
}

/// `^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$`.
#[must_use]
pub fn valid_route_id(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().is_some_and(|first| first.is_ascii_alphanumeric())
        && id.len() <= 128
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-'))
}

/// Milliseconds since the Unix epoch as RFC 3339 UTC with milliseconds.
#[must_use]
pub fn rfc3339(ms: i64) -> Option<String> {
    let seconds = ms.checked_div_euclid(1_000)?;
    let millis = ms.rem_euclid(1_000);
    let days = seconds.div_euclid(86_400);
    let time = seconds.rem_euclid(86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (0..=9999).contains(&year).then(|| {
        format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
            time / 3_600,
            time / 60 % 60,
            time % 60
        )
    })
}
