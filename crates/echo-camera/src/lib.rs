//! The physical camera shutter is independent of the microphone mute. On some
//! boards the mute button also cuts the camera in the kernel, so the bridge
//! refuses the camera while muted there, as it does a closed shutter. Those
//! facts, and each board's snapshot window, are in `board`.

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

mod board;
pub use board::{Board, MuteCuts, QUICK_CAPTURE_WINDOW, SLOW_CAPTURE_WINDOW};

#[cfg(any(test, target_os = "android"))]
mod switch;
