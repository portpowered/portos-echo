//! One admission path for wakes into the voice owner.
mod inbox;
mod live;
mod text;
pub(crate) mod upload;

pub(crate) use inbox::{Via, WakeInbox, WakeRefused};
pub(crate) use live::{CallInbox, LiveWakes, PendingWake, Settlement};
pub(crate) use text::wake_text;

use serde_json::{Map, Value};

pub(crate) struct Wake {
    pub origin: WakeOrigin,
    pub text: String,
    pub params: Option<Map<String, Value>>,
    pub speak: bool,
    pub mode: WakeMode,
    pub loop_id: Option<WakeId>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct WakeId(pub String);

#[derive(Clone, Copy)]
pub(crate) enum WakeOrigin {
    Portos,
    Timer,
    Schedule,
    Loop,
    Watch,
    Screen,
    Local,
}

impl WakeOrigin {
    pub(crate) const fn name(self) -> &'static str {
        let mut names = [""; Self::Local as usize + 1];
        names[Self::Portos as usize] = "portos";
        names[Self::Timer as usize] = "timer";
        names[Self::Schedule as usize] = "schedule";
        names[Self::Loop as usize] = "loop";
        names[Self::Watch as usize] = "watch";
        names[Self::Screen as usize] = "screen";
        names[Self::Local as usize] = "local";
        names[self as usize]
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WakeMode {
    InjectOrStart,
    InjectOnly,
}

impl WakeMode {
    const fn name(self) -> &'static str {
        match self {
            Self::InjectOrStart => "inject_or_start",
            Self::InjectOnly => "inject_only",
        }
    }
}

#[cfg(test)]
mod tests;
