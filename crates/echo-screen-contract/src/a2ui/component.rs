//! One component of a surface: its envelope fields and one of the 24
//! components the two catalogs define. A name outside both is refused, with the
//! component's id in the diagnostic.

use super::basic::{
    AudioPlayer, Button, Card, CheckBox, ChoicePicker, DateTimeInput, Divider, Flex, Icon, Image, List, Modal, Slider,
    Tabs, Text, TextField, Video,
};
use super::echo::{CameraStream, CameraView, Gallery, Map, Timer, WebVideo};
use super::values::{COMMON_FIELDS, Common};
use serde::de::{DeserializeOwned, Error as _};
use serde::ser::{Error as _, SerializeMap};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map as JsonMap, Value};

/// Which catalog defines a component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Catalog {
    Basic,
    Echo,
}

macro_rules! kinds {
    ($($name:ident($ty:ty) = $catalog:ident),+ $(,)?) => {
        /// A component's own fields, named by its `component` field.
        #[derive(Debug, Clone, PartialEq)]
        pub enum Kind { $($name($ty)),+ }

        /// Every component name with the catalog that defines it.
        pub const NAMES: &[(&str, Catalog)] = &[$((stringify!($name), Catalog::$catalog)),+];

        impl Kind {
            #[must_use]
            pub fn name(&self) -> &'static str {
                match self { $(Self::$name(_) => stringify!($name)),+ }
            }

            fn to_fields(&self) -> Result<Value, serde_json::Error> {
                match self { $(Self::$name(fields) => serde_json::to_value(fields)),+ }
            }

            fn from_fields(name: &str, fields: Value) -> Option<Result<Self, serde_json::Error>> {
                match name {
                    $(stringify!($name) => Some(parse(fields).map(Self::$name)),)+
                    _ => None,
                }
            }
        }
    };
}

kinds! {
    Text(Text) = Basic,
    Image(Image) = Basic,
    Icon(Icon) = Basic,
    Video(Video) = Basic,
    AudioPlayer(AudioPlayer) = Basic,
    Row(Flex) = Basic,
    Column(Flex) = Basic,
    List(List) = Basic,
    Card(Card) = Basic,
    Tabs(Tabs) = Basic,
    Modal(Modal) = Basic,
    Divider(Divider) = Basic,
    Button(Button) = Basic,
    TextField(TextField) = Basic,
    CheckBox(CheckBox) = Basic,
    ChoicePicker(ChoicePicker) = Basic,
    Slider(Slider) = Basic,
    DateTimeInput(DateTimeInput) = Basic,
    Gallery(Gallery) = Echo,
    Map(Map) = Echo,
    WebVideo(WebVideo) = Echo,
    Timer(Timer) = Echo,
    CameraView(CameraView) = Echo,
    CameraStream(CameraStream) = Echo,
}

fn parse<T: DeserializeOwned>(fields: Value) -> Result<T, serde_json::Error> {
    serde_json::from_value(fields)
}

impl Kind {
    #[must_use]
    pub fn catalog(&self) -> Catalog {
        NAMES
            .iter()
            .find(|(name, _)| *name == self.name())
            .map_or(Catalog::Basic, |(_, catalog)| *catalog)
    }
}

/// One entry of a `components` list.
#[derive(Debug, Clone, PartialEq)]
pub struct Component {
    pub common: Common,
    pub kind: Kind,
}

impl Serialize for Component {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let common = serde_json::to_value(&self.common).map_err(S::Error::custom)?;
        let fields = self.kind.to_fields().map_err(S::Error::custom)?;
        let (Value::Object(common), Value::Object(fields)) = (common, fields) else {
            return Err(S::Error::custom("a component serializes to an object"));
        };
        let mut map = serializer.serialize_map(Some(common.len() + fields.len() + 1))?;
        map.serialize_entry("id", &self.common.id)?;
        map.serialize_entry("component", self.kind.name())?;
        for (key, value) in common.iter().filter(|(key, _)| *key != "id").chain(fields.iter()) {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for Component {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let Value::Object(mut fields) = Value::deserialize(deserializer)? else {
            return Err(D::Error::custom("a component is a JSON object"));
        };
        let id = match fields.get("id") {
            Some(Value::String(id)) => id.clone(),
            _ => return Err(D::Error::custom("a component needs a string `id`")),
        };
        let Some(Value::String(name)) = fields.remove("component") else {
            return Err(D::Error::custom(format!("component `{id}`: missing field `component`")));
        };
        let mut common = JsonMap::new();
        for key in COMMON_FIELDS {
            if let Some(value) = fields.remove(key) {
                common.insert(key.into(), value);
            }
        }
        let common: Common = serde_json::from_value(Value::Object(common))
            .map_err(|error| D::Error::custom(format!("component `{id}`: {error}")))?;
        let kind = Kind::from_fields(&name, Value::Object(fields))
            .ok_or_else(|| D::Error::custom(format!("component `{id}`: `{name}` is in neither catalog")))?
            .map_err(|error| D::Error::custom(format!("component `{id}` ({name}): {error}")))?;
        Ok(Self { common, kind })
    }
}
