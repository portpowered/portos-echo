//! The board the satellite reads is the one named by `ro.product.device`
//! (`build/boards.rs`); a device without a board of its own is refused.

#![expect(unsafe_code, reason = "Exercise the native board selection")]

use std::ffi::{CStr, c_char, c_int};

unsafe extern "C" {
    fn echo_hassmic_board_select(device: *const c_char) -> c_int;
    fn echo_hassmic_model() -> *const c_char;
}

/// Selects the board for `device`; returns whether it was taken and the model
/// the satellite then reports.
fn select(device: &CStr) -> (bool, String) {
    // SAFETY: the device name is NUL-terminated and only read. The one test in
    // this binary that touches the native board runs alone, before any
    // satellite thread, and the model is a static, terminated C string.
    unsafe {
        let taken = echo_hassmic_board_select(device.as_ptr()) == 0;
        (
            taken,
            CStr::from_ptr(echo_hassmic_model()).to_string_lossy().into_owned(),
        )
    }
}

#[test]
fn each_device_gets_its_own_board_and_an_unknown_one_is_refused() {
    let cronos = (true, "Echo Show 5 2nd gen (cronos)".to_owned());
    let athena = (true, "Echo Show 8 2nd gen (athena)".to_owned());
    assert_eq!(select(c"cronos"), cronos);
    // The untested 1st gen Shows resolve to upstream's boards (docs/devices.md).
    assert_eq!(select(c"checkers"), (true, "Echo Show 5 (checkers)".to_owned()));
    assert_eq!(select(c"crown"), (true, "Echo Show 8 (crown)".to_owned()));
    assert_eq!(select(c"athena"), athena);
    // A refusal leaves the board chosen before; a prefix or suffix is not a match.
    for unknown in [c"hypnos", c"rhodes", c"athena_puffin", c"cron", c""] {
        assert_eq!(select(unknown), (false, athena.1.clone()), "{unknown:?}");
    }
}
