//! One admission path for wakes into the voice owner, and the session admission hub they and the
//! endpoint share (`admission`).
pub mod admission;
mod client_tool;
pub mod cron;
mod inbox;
mod live;
pub mod park;
mod text;
pub mod upload;

pub use client_tool::ClientTool;
pub use echo_core_api::WakeId;
pub use inbox::{Via, WakeInbox, WakeRefused};
pub use live::{CallInbox, LiveWakes, PendingWake, Settlement};
pub use live::{LoopCapture, WakeReply};
pub use text::wake_text;

use serde_json::{Map, Value};

pub struct Wake {
    pub origin: WakeOrigin,
    pub text: String,
    pub params: Option<Map<String, Value>>,
    pub speak: bool,
    pub mode: WakeMode,
    pub loop_id: Option<WakeId>,
}

#[derive(Clone, Copy)]
pub enum WakeOrigin {
    Portos,
    Timer,
    Schedule,
    Loop,
    Watch,
    Screen,
    Local,
}

impl WakeOrigin {
    #[must_use]
    pub const fn name(self) -> &'static str {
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
pub enum WakeMode {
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
