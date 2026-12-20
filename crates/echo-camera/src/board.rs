//! Each board's camera facts, from the model, never a guess at runtime
//! (docs/devices.md): whether the microphone mute also cuts the camera, and how
//! long a snapshot may take.
//!
//! On the Echo Show 5 2nd gen (cronos) the mute button powers the camera
//! sensor down in the kernel: the sensor driver logs "Mute on will not init
//! sensor" and every open fails until unmute. On the Echo Show 8 2nd gen
//! (athena) mute is microphone-only and the camera follows its shutter alone.
//!
//! cronos has a Camera1 HAL behind the Camera2 shim (LEGACY): its still lands
//! about 2.9 s after the command arrives, so it gets the slow window. athena's
//! still takes about 1.3 s and keeps the quick one.
use std::time::Duration;

/// What muting does to the camera on a board.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MuteCuts {
    /// Muting also cuts the camera: refuse it while muted.
    Camera,
    /// Muting is microphone-only: the camera follows its shutter alone.
    MicOnly,
    /// No fact for this board: a camera failure while muted is put down to mute.
    #[default]
    Unknown,
}

/// A snapshot's window on a board whose still is quick (athena).
pub const QUICK_CAPTURE_WINDOW: Duration = Duration::from_secs(3);
/// A snapshot's window on a slow legacy camera, and on a board with no fact:
/// the longest any board gets.
pub const SLOW_CAPTURE_WINDOW: Duration = Duration::from_secs(6);

/// One board's camera facts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Board {
    pub mute_cuts: MuteCuts,
    /// The longest a snapshot may take, from the command's arrival to its reply.
    pub capture_window: Duration,
}

impl Board {
    /// The board's facts by its `ro.product.device` codename.
    #[must_use]
    pub fn of(device: &str) -> Self {
        match device {
            // checkers and crown are the same MT8163 family as cronos; unverified on a device.
            "cronos" | "checkers" | "crown" => Self {
                mute_cuts: MuteCuts::Camera,
                capture_window: SLOW_CAPTURE_WINDOW,
            },
            "athena" => Self {
                mute_cuts: MuteCuts::MicOnly,
                capture_window: QUICK_CAPTURE_WINDOW,
            },
            _ => Self::default(),
        }
    }

    /// This Echo's facts, from its `ro.product.device`.
    #[cfg(target_os = "android")]
    #[must_use]
    pub fn this() -> Self {
        device().map_or_else(Self::default, |device| Self::of(&device))
    }
}

/// A board with no fact: mute unknown, and the slow window.
impl Default for Board {
    fn default() -> Self {
        Self {
            mute_cuts: MuteCuts::Unknown,
            capture_window: SLOW_CAPTURE_WINDOW,
        }
    }
}

#[cfg(target_os = "android")]
#[expect(unsafe_code, reason = "Read one Android system property")]
fn device() -> Option<String> {
    // libc::PROP_VALUE_MAX, the most a property's value takes, terminator included.
    let mut value: [libc::c_char; 92] = [0; 92];
    // SAFETY: the name is a terminated static string and the buffer holds
    // PROP_VALUE_MAX bytes, the most the call writes, terminator included.
    let length = unsafe { libc::__system_property_get(c"ro.product.device".as_ptr(), value.as_mut_ptr()) };
    if length <= 0 {
        return None;
    }
    // SAFETY: a positive return leaves a terminated string in the buffer.
    let device = unsafe { std::ffi::CStr::from_ptr(value.as_ptr()) };
    device.to_str().ok().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::{Board, MuteCuts, QUICK_CAPTURE_WINDOW, SLOW_CAPTURE_WINDOW};

    #[test]
    fn each_board_says_whether_mute_cuts_its_camera_and_how_long_a_snapshot_takes() {
        let facts = |device| {
            let board = Board::of(device);
            (board.mute_cuts, board.capture_window)
        };
        assert_eq!(facts("cronos"), (MuteCuts::Camera, SLOW_CAPTURE_WINDOW));
        assert_eq!(facts("athena"), (MuteCuts::MicOnly, QUICK_CAPTURE_WINDOW));
        assert_eq!(facts("checkers"), (MuteCuts::Camera, SLOW_CAPTURE_WINDOW));
        assert_eq!(facts("crown"), (MuteCuts::Camera, SLOW_CAPTURE_WINDOW));
        for unknown in ["hypnos", "cron", ""] {
            assert_eq!(facts(unknown), (MuteCuts::Unknown, SLOW_CAPTURE_WINDOW), "{unknown}");
        }
        assert!(QUICK_CAPTURE_WINDOW < SLOW_CAPTURE_WINDOW);
    }
}
