//! Whether the microphone mute also cuts the camera, per board: a fact from
//! each model, never a guess at runtime (docs/devices.md).
//!
//! On the Echo Show 5 2nd gen (cronos) the mute button powers the camera
//! sensor down in the kernel: the sensor driver logs "Mute on will not init
//! sensor" and every open fails until unmute. On the Echo Show 8 2nd gen
//! (athena) mute is microphone-only and the camera follows its shutter alone.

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

/// The board's fact by its `ro.product.device` codename.
#[must_use]
pub fn mute_cuts(device: &str) -> MuteCuts {
    match device {
        // checkers and crown are the same MT8163 family as cronos; unverified on a device.
        "cronos" | "checkers" | "crown" => MuteCuts::Camera,
        "athena" => MuteCuts::MicOnly,
        _ => MuteCuts::Unknown,
    }
}

/// This Echo's fact, from its `ro.product.device`.
#[cfg(target_os = "android")]
#[must_use]
pub fn this_board() -> MuteCuts {
    device().map_or(MuteCuts::Unknown, |device| mute_cuts(&device))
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
    use super::{MuteCuts, mute_cuts};

    #[test]
    fn each_board_says_whether_mute_cuts_its_camera() {
        assert_eq!(mute_cuts("cronos"), MuteCuts::Camera);
        assert_eq!(mute_cuts("athena"), MuteCuts::MicOnly);
        assert_eq!(mute_cuts("checkers"), MuteCuts::Camera);
        assert_eq!(mute_cuts("crown"), MuteCuts::Camera);
        for unknown in ["hypnos", "cron", ""] {
            assert_eq!(mute_cuts(unknown), MuteCuts::Unknown, "{unknown}");
        }
    }
}
