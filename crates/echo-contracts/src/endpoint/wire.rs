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
    capability::{ASSISTANT_SESSION, RouteInterface, SNAPSHOT, SPEAKER},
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
/// The route's profile in the Port OS Device plugin.
pub const PLUGIN_PROFILE_ID: &str = "assistant-display";
pub const MANUFACTURER: &str = "Amazon";
/// Port OS refuses a larger route declaration.
pub const MAX_DECLARATION_BYTES: usize = 65_536;

/// Each reason code as Port OS's dispatch error `(code, type, family)`. A
/// code missing here is reported as a provider internal error.
pub const ERRORS: [(&str, &str, &str); 12] = [
    ("BUSY", "ENDPOINT_BUSY", "ENDPOINT_STATE_CONFLICT"),
    ("CAMERA_BUSY", "ENDPOINT_BUSY", "ENDPOINT_STATE_CONFLICT"),
    ("MUTED", "NOT_SUPPORTED_IN_CURRENT_MODE", "ENDPOINT_STATE_CONFLICT"),
    ("DISABLED", "NOT_SUPPORTED_IN_CURRENT_MODE", "ENDPOINT_STATE_CONFLICT"),
    ("SHUTTERED", "NOT_SUPPORTED_IN_CURRENT_MODE", "ENDPOINT_STATE_CONFLICT"),
    ("NOT_READY", "PROVIDER_SERVICE_UNAVAILABLE", "ENDPOINT_UNAVAILABLE"),
    ("INVALID_REQUEST", "INVALID_VALUE", "REQUEST_INVALID"),
    ("NOT_FOUND", "ENDPOINT_UNREACHABLE", "ENDPOINT_NOT_FOUND"),
    ("NOT_SUPPORTED", "INVALID_DIRECTIVE", "REQUEST_INVALID"),
    ("UNSUPPORTED_COMMAND", "INVALID_DIRECTIVE", "REQUEST_INVALID"),
    ("TIMEOUT", "PROVIDER_TIMEOUT", "PROVIDER_TIMEOUT"),
    ("CAMERA_ERROR", "PROVIDER_INTERNAL_ERROR", "PROVIDER_BAD_RESPONSE"),
];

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
        Reply::Snapshot(snapshot) => (SNAPSHOT, "get-snapshot-response", snapshot_response(snapshot, sampled)),
        Reply::StartSession(start) => (ASSISTANT_SESSION, "start-session-response", json!(start)),
        Reply::EndSession(end) => (ASSISTANT_SESSION, "end-session-response", json!(end)),
        Reply::Surface(surface) => (GENERATIVE_UI, "get-surface-response", json!(surface)),
        Reply::Components(components) => (GENERATIVE_UI, "get-components-response", json!(components)),
        Reply::Error(error) => {
            let (kind, family) = dispatch(error.code);
            let mut body = json!({ "type": kind, "family": family, "code": error.code });
            if let Some(message) = error.message() {
                body["message"] = json!(message);
            }
            (CONTROL_ROUTES_PROVIDER, ERROR_DISPATCH, json!({ "error": body }))
        }
    };
    Message::new(route, interface, name, token, payload)
}

/// A reason code's dispatch error `(type, family)`.
#[must_use]
pub fn dispatch(code: &str) -> (&'static str, &'static str) {
    ERRORS.iter().find(|(known, ..)| *known == code).map_or(
        ("PROVIDER_INTERNAL_ERROR", "PROVIDER_BAD_RESPONSE"),
        |(_, kind, family)| (*kind, *family),
    )
}

fn snapshot_response(snapshot: &SnapshotReply, sampled: Option<&str>) -> Value {
    let image = json!({
        "mimeType": "image/jpeg", "width": snapshot.width, "height": snapshot.height, "data": snapshot.data,
    });
    json!({ "image": image, "timeOfSample": sampled })
}

/// The route's attributes in this report, each `{namespace, name, version,
/// value: {value}, sampledAt?}`. Without an active session the session id and
/// origin are listed unavailable.
fn item(route: &str, report: &Report, sampled: Option<&str>) -> Value {
    let mut attributes = Vec::new();
    let mut unavailable = Vec::new();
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
        match (session_id, origin) {
            (Some(id), Some(origin)) => {
                push(ASSISTANT_SESSION, "session-id", json!(id));
                push(ASSISTANT_SESSION, "origin", json!(origin));
            }
            _ => {
                for name in ["session-id", "origin"] {
                    let namespace = format!("{CAPABILITY_PREFIX}{ASSISTANT_SESSION}");
                    unavailable.push(json!({ "namespace": namespace, "name": name, "version": VERSION }));
                }
            }
        }
    }
    if let Some(ExpressionState { value }) = report.expression {
        push(FACIAL_EXPRESSION, "expression", json!(value));
    }
    let mut item = Map::new();
    item.insert("associatedPluginRouteId".into(), json!(route));
    item.insert("attributes".into(), Value::Array(attributes));
    if !unavailable.is_empty() {
        item.insert("unavailableAttributes".into(), Value::Array(unavailable));
    }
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
        "name": plain(identity.device_name),
        "pluginProfileId": PLUGIN_PROFILE_ID,
        "ontologicalTypes": ["VOICE_ASSISTANT", "CAMERA"],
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
