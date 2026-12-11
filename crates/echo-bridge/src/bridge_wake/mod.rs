//! One admission path for wakes into the voice owner.
mod inbox;
mod text;

pub(crate) use inbox::{Via, WakeInbox};
pub(crate) use text::wake_text;

use serde_json::{Map, Value};

pub(crate) struct Wake {
    pub origin: WakeOrigin,
    pub text: String,
    pub params: Option<Map<String, Value>>,
    pub mode: WakeMode,
}

#[derive(Clone, Copy)]
pub(crate) enum WakeOrigin {
    Portos,
    Screen,
}

impl WakeOrigin {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Portos => "portos",
            Self::Screen => "screen",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WakeMode {
    InjectOrStart,
    InjectOnly,
}

#[cfg(test)]
mod tests;
