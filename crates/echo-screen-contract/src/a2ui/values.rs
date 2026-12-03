//! A2UI 1.0 common types (`common_types.json`): bindings, function calls,
//! child lists, actions and the component envelope's own fields.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// A JSON Pointer into the surface's data model: `{"@path": "/a/b"}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DataBinding {
    #[serde(rename = "@path")]
    pub path: String,
}

/// A named function from the surface's catalogs: `{"@call": "name", "args": {...}}`.
/// The arguments stay JSON; `validate` checks the name against the catalogs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FunctionCall {
    #[serde(rename = "@call")]
    pub call: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Map<String, Value>>,
    #[serde(rename = "catalogId", default, skip_serializing_if = "Option::is_none")]
    pub catalog_id: Option<String>,
}

/// A literal, a data binding or a function call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Dynamic<T> {
    Literal(T),
    Binding(DataBinding),
    Call(FunctionCall),
}

pub type DynamicString = Dynamic<String>;
pub type DynamicNumber = Dynamic<f64>;
pub type DynamicBoolean = Dynamic<bool>;
pub type DynamicStringList = Dynamic<Vec<String>>;

/// Children: a static list of component ids, or a template over a data model list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ChildList {
    Static(Vec<String>),
    Template(ChildTemplate),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChildTemplate {
    #[serde(rename = "componentId")]
    pub component_id: String,
    pub path: String,
}

/// What a control does: an event for the agent, or a local function.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Action {
    Event(EventAction),
    Function(FunctionAction),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventAction {
    pub event: ActionEvent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionEvent {
    pub name: String,
    #[serde(rename = "userMessage", default, skip_serializing_if = "Option::is_none")]
    pub user_message: Option<DynamicString>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FunctionAction {
    #[serde(rename = "functionCall")]
    pub function_call: FunctionCall,
}

/// One renderer-side check on an input component.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckRule {
    pub condition: CheckCondition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CheckCondition {
    Binding(DataBinding),
    Call(FunctionCall),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Accessibility {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<DynamicString>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<DynamicString>,
}

/// Vendor extension metadata; the keys are kept as sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Map<String, Value>>,
}

/// The envelope fields every component carries besides its `component` name.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Common {
    pub id: String,
    #[serde(rename = "@catalogId", default, skip_serializing_if = "Option::is_none")]
    pub catalog_id: Option<String>,
    #[serde(rename = "@accessibility", default, skip_serializing_if = "Option::is_none")]
    pub accessibility: Option<Accessibility>,
    #[serde(rename = "@metadata", default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Metadata>,
}

/// The common fields' wire names, split from a component object before its own fields are read.
pub(crate) const COMMON_FIELDS: [&str; 4] = ["id", "@catalogId", "@accessibility", "@metadata"];
