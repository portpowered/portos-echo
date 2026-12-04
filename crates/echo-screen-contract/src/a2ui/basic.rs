//! The A2UI 1.0 basic catalog's 18 components, field for field. The
//! envelope fields (`id`, `@catalogId`, ...) live in [`super::values::Common`].

use super::values::{
    Action, CheckRule, ChildList, DataBinding, DynamicBoolean, DynamicNumber, DynamicString, DynamicStringList,
};
use serde::{Deserialize, Serialize};

macro_rules! closed_enum {
    ($name:ident { $($variant:ident),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub enum $name { $($variant),+ }
    };
}

// `caption` and `body` are A2UI 1.0's; `h1` to `h3` and `strong` are the Echo's
// additions for long content (MCP connections Task 14), drawn by the page.
closed_enum!(TextVariant {
    Caption,
    Body,
    H1,
    H2,
    H3,
    Strong
});
closed_enum!(ImageFit {
    Contain,
    Cover,
    Fill,
    None,
    ScaleDown
});
closed_enum!(ImageVariant {
    Icon,
    Avatar,
    SmallFeature,
    MediumFeature,
    LargeFeature,
    Header
});
closed_enum!(Justify {
    Center,
    End,
    SpaceAround,
    SpaceBetween,
    SpaceEvenly,
    Start,
    Stretch
});
closed_enum!(Align {
    Start,
    Center,
    End,
    Stretch
});
closed_enum!(Direction { Vertical, Horizontal });
closed_enum!(Axis { Horizontal, Vertical });
closed_enum!(ButtonVariant {
    Default,
    Primary,
    Borderless
});
closed_enum!(TextFieldVariant {
    LongText,
    Number,
    ShortText,
    Obscured
});
closed_enum!(ChoiceVariant {
    MultipleSelection,
    MutuallyExclusive
});
closed_enum!(ChoiceStyle { Checkbox, Chips });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Text {
    pub text: DynamicString,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<TextVariant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Image {
    pub url: DynamicString,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<DynamicString>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit: Option<ImageFit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<ImageVariant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
}

/// A named icon (checked against [`super::validate::ICON_NAMES`]), an SVG path or a binding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum IconName {
    Named(String),
    Svg(SvgPath),
    Binding(DataBinding),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SvgPath {
    #[serde(rename = "svgPath")]
    pub svg_path: DynamicString,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Icon {
    pub name: IconName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Video {
    pub url: DynamicString,
    #[serde(rename = "posterUrl", default, skip_serializing_if = "Option::is_none")]
    pub poster_url: Option<DynamicString>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioPlayer {
    pub url: DynamicString,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<DynamicString>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
}

/// `Row` and `Column` share their fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Flex {
    pub children: ChildList,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub justify: Option<Justify>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<Align>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct List {
    pub children: ChildList,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<Direction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<Align>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Card {
    pub child: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tab {
    pub title: DynamicString,
    pub child: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tabs {
    pub tabs: Vec<Tab>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Modal {
    pub trigger: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Divider {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis: Option<Axis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Button {
    pub child: String,
    pub action: Action,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<ButtonVariant>,
    #[serde(rename = "@checks", default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<Vec<CheckRule>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextField {
    pub label: DynamicString,
    pub value: DynamicString,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<DynamicString>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<TextFieldVariant>,
    #[serde(rename = "@checks", default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<Vec<CheckRule>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckBox {
    pub label: DynamicString,
    pub value: DynamicBoolean,
    #[serde(rename = "@checks", default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<Vec<CheckRule>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChoiceOption {
    pub label: DynamicString,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChoicePicker {
    pub options: Vec<ChoiceOption>,
    pub value: DynamicStringList,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<DynamicString>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<ChoiceVariant>,
    #[serde(rename = "displayStyle", default, skip_serializing_if = "Option::is_none")]
    pub display_style: Option<ChoiceStyle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filterable: Option<bool>,
    #[serde(rename = "@checks", default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<Vec<CheckRule>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slider {
    pub max: f64,
    pub value: DynamicNumber,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<DynamicString>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<u32>,
    #[serde(rename = "@checks", default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<Vec<CheckRule>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DateTimeInput {
    pub value: DynamicString,
    #[serde(rename = "enableDate", default, skip_serializing_if = "Option::is_none")]
    pub enable_date: Option<bool>,
    #[serde(rename = "enableTime", default, skip_serializing_if = "Option::is_none")]
    pub enable_time: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<DynamicString>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<DynamicString>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<DynamicString>,
    #[serde(rename = "@checks", default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<Vec<CheckRule>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
}
