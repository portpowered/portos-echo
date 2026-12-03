//! The A2UI 1.0 envelopes: `{"version":"1.0","<kind>":{...}}`, one kind per message.

use super::VERSION;
use super::component::Component;
use super::values::{FunctionCall, Metadata};
use serde::de::{DeserializeOwned, Error as _};
use serde::ser::{Error as _, SerializeMap};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateSurface {
    #[serde(rename = "surfaceId")]
    pub surface_id: String,
    #[serde(rename = "catalogId", default, skip_serializing_if = "Option::is_none")]
    pub catalog_id: Option<String>,
    #[serde(rename = "sendDataModel", default, skip_serializing_if = "Option::is_none")]
    pub send_data_model: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub components: Option<Vec<Component>>,
    #[serde(rename = "dataModel", default, skip_serializing_if = "Option::is_none")]
    pub data_model: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Metadata>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateComponents {
    #[serde(rename = "surfaceId")]
    pub surface_id: String,
    pub components: Vec<Component>,
}

/// `value: null` deletes what `path` names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateDataModel {
    #[serde(rename = "surfaceId")]
    pub surface_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteSurface {
    #[serde(rename = "surfaceId")]
    pub surface_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallRendererFunction {
    #[serde(rename = "surfaceId", default, skip_serializing_if = "Option::is_none")]
    pub surface_id: Option<String>,
    #[serde(rename = "functionCallId")]
    pub function_call_id: String,
    #[serde(rename = "callFunction")]
    pub call_function: FunctionCall,
}

/// A message from the agent (the bridge) to the page.
#[derive(Debug, Clone, PartialEq)]
pub enum ServerMessage {
    CreateSurface(CreateSurface),
    UpdateComponents(UpdateComponents),
    UpdateDataModel(UpdateDataModel),
    DeleteSurface(DeleteSurface),
    CallRendererFunction(CallRendererFunction),
}

impl ServerMessage {
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::CreateSurface(_) => "createSurface",
            Self::UpdateComponents(_) => "updateComponents",
            Self::UpdateDataModel(_) => "updateDataModel",
            Self::DeleteSurface(_) => "deleteSurface",
            Self::CallRendererFunction(_) => "callRendererFunction",
        }
    }

    /// The surface the message is about, when it names one.
    #[must_use]
    pub fn surface_id(&self) -> Option<&str> {
        match self {
            Self::CreateSurface(body) => Some(&body.surface_id),
            Self::UpdateComponents(body) => Some(&body.surface_id),
            Self::UpdateDataModel(body) => Some(&body.surface_id),
            Self::DeleteSurface(body) => Some(&body.surface_id),
            Self::CallRendererFunction(body) => body.surface_id.as_deref(),
        }
    }

    fn body(&self) -> Result<Value, serde_json::Error> {
        match self {
            Self::CreateSurface(body) => serde_json::to_value(body),
            Self::UpdateComponents(body) => serde_json::to_value(body),
            Self::UpdateDataModel(body) => serde_json::to_value(body),
            Self::DeleteSurface(body) => serde_json::to_value(body),
            Self::CallRendererFunction(body) => serde_json::to_value(body),
        }
    }

    fn from_body(kind: &str, body: Value) -> Option<Result<Self, serde_json::Error>> {
        Some(match kind {
            "createSurface" => parse(body).map(Self::CreateSurface),
            "updateComponents" => parse(body).map(Self::UpdateComponents),
            "updateDataModel" => parse(body).map(Self::UpdateDataModel),
            "deleteSurface" => parse(body).map(Self::DeleteSurface),
            "callRendererFunction" => parse(body).map(Self::CallRendererFunction),
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionReport {
    pub name: String,
    #[serde(rename = "surfaceId")]
    pub surface_id: String,
    #[serde(rename = "sourceComponentId")]
    pub source_component_id: String,
    pub timestamp: String,
    pub context: Map<String, Value>,
    #[serde(rename = "userMessage", default, skip_serializing_if = "Option::is_none")]
    pub user_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Metadata>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FunctionError {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FunctionResponse {
    #[serde(rename = "functionCallId")]
    pub function_call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<FunctionError>,
}

/// A renderer-side error. Validation errors carry `path`; ours (`EMBED_REFUSED`,
/// `RENDER_FAILED`) carry `surfaceId`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RendererError {
    pub code: String,
    pub message: String,
    #[serde(rename = "surfaceId", default, skip_serializing_if = "Option::is_none")]
    pub surface_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(rename = "functionCallId", default, skip_serializing_if = "Option::is_none")]
    pub function_call_id: Option<String>,
}

/// A message from the page to the bridge. `callAgentFunction` is refused.
#[derive(Debug, Clone, PartialEq)]
pub enum ClientMessage {
    Action(ActionReport),
    RendererFunctionResponse(FunctionResponse),
    Error(RendererError),
}

impl ClientMessage {
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Action(_) => "action",
            Self::RendererFunctionResponse(_) => "rendererFunctionResponse",
            Self::Error(_) => "error",
        }
    }

    fn body(&self) -> Result<Value, serde_json::Error> {
        match self {
            Self::Action(body) => serde_json::to_value(body),
            Self::RendererFunctionResponse(body) => serde_json::to_value(body),
            Self::Error(body) => serde_json::to_value(body),
        }
    }

    fn from_body(kind: &str, body: Value) -> Option<Result<Self, serde_json::Error>> {
        Some(match kind {
            "action" => parse(body).map(Self::Action),
            "rendererFunctionResponse" => parse(body).map(Self::RendererFunctionResponse),
            "error" => parse(body).map(Self::Error),
            _ => return None,
        })
    }
}

fn parse<T: DeserializeOwned>(body: Value) -> Result<T, serde_json::Error> {
    serde_json::from_value(body)
}

fn write<S: Serializer>(serializer: S, kind: &str, body: Result<Value, serde_json::Error>) -> Result<S::Ok, S::Error> {
    let body = body.map_err(S::Error::custom)?;
    let mut map = serializer.serialize_map(Some(2))?;
    map.serialize_entry("version", VERSION)?;
    map.serialize_entry(kind, &body)?;
    map.end()
}

/// Splits an envelope into its kind and body, checking the version and that
/// exactly one kind is present.
fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<(String, Value), D::Error> {
    let Value::Object(mut fields) = Value::deserialize(deserializer)? else {
        return Err(D::Error::custom("an A2UI message is a JSON object"));
    };
    match fields.remove("version") {
        Some(Value::String(version)) if version == VERSION => {}
        Some(other) => {
            return Err(D::Error::custom(format!(
                "unsupported A2UI version {other}; expected \"1.0\""
            )));
        }
        None => return Err(D::Error::missing_field("version")),
    }
    let mut kinds = fields.into_iter();
    match (kinds.next(), kinds.next()) {
        (Some((kind, body)), None) => Ok((kind, body)),
        (None, _) => Err(D::Error::custom("an A2UI message names one kind; found none")),
        (Some((first, _)), Some((second, _))) => Err(D::Error::custom(format!(
            "an A2UI message names one kind; found `{first}` and `{second}`"
        ))),
    }
}

impl Serialize for ServerMessage {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        write(serializer, self.kind(), self.body())
    }
}

impl<'de> Deserialize<'de> for ServerMessage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (kind, body) = read(deserializer)?;
        let message = match kind.as_str() {
            "agentFunctionResponse" => {
                return Err(D::Error::custom(
                    "`agentFunctionResponse` is not used: the page calls no agent function",
                ));
            }
            _ => Self::from_body(&kind, body)
                .ok_or_else(|| D::Error::custom(format!("unknown A2UI message `{kind}`")))?,
        };
        message.map_err(|error| D::Error::custom(format!("{kind}: {error}")))
    }
}

impl Serialize for ClientMessage {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        write(serializer, self.kind(), self.body())
    }
}

impl<'de> Deserialize<'de> for ClientMessage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (kind, body) = read(deserializer)?;
        let message = match kind.as_str() {
            "callAgentFunction" => {
                return Err(D::Error::custom(
                    "`callAgentFunction` is refused: the bridge runs no agent function",
                ));
            }
            _ => Self::from_body(&kind, body)
                .ok_or_else(|| D::Error::custom(format!("unknown A2UI message `{kind}`")))?,
        };
        message.map_err(|error| D::Error::custom(format!("{kind}: {error}")))
    }
}
