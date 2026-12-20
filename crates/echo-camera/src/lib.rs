//! The physical camera shutter is independent of the microphone mute. On some
//! boards the mute button also cuts the camera in the kernel (`mute`), so the
//! bridge refuses the camera while muted there, as it does a closed shutter.

/// A fresh switch reading or a sticky observation during a capture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Shutter {
    Open,
    Closed,
    Unknown,
}

#[cfg(target_os = "android")]
mod evdev;
#[cfg(target_os = "android")]
pub use evdev::Observation;

mod mute;
#[cfg(target_os = "android")]
pub use mute::this_board;
pub use mute::{MuteCuts, mute_cuts};

#[cfg(any(test, target_os = "android"))]
mod switch;
