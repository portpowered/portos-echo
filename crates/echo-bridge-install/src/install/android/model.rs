//! The Echo models and firmware builds A2 installs on (ADR 0041).

use echo_boot::Result;

use super::super::policy::Owner;

/// Each supported firmware: `ro.product.device`, the property that names the
/// build, its value, and who owns the policy file A2 depends on.
const SUPPORTED: [(&str, &str, &str, Owner); 4] = [
    // Echo Show 8 (2nd gen), Android 9: A2 patches the policy in /vendor.
    ("athena", "ro.build.display.id", "PS75751.7809N", Owner::Vendor),
    ("athena", "ro.build.display.id", "PS75741.7080N", Owner::Vendor),
    // Echo Show 5 (2nd gen), Android 7.1: the root boot image carries the policy.
    (
        "cronos",
        "ro.build.version.incremental",
        "0013759593604",
        Owner::BootImage,
    ),
    (
        "cronos",
        "ro.build.version.incremental",
        "0013222532484",
        Owner::BootImage,
    ),
];

/// Models nobody has installed on yet (docs/devices.md), on any firmware:
/// Android 7.1 MT8163 Shows like cronos, so their root boot image is assumed
/// to carry the policy as cronos's does. Best effort, never by default.
/// Each refusal without the opt-in names the model and the doc.
const UNTESTED: [(&str, Owner, &str); 2] = [
    ("checkers", Owner::BootImage, UNTESTED_CHECKERS),
    ("crown", Owner::BootImage, UNTESTED_CROWN),
];

pub(super) const UNSUPPORTED: &str = "unsupported Echo model or firmware";
const UNTESTED_CHECKERS: &str =
    "Echo Show 5 1st gen (checkers) is untested: read docs/devices.md, then opt in with --untested-board";
const UNTESTED_CROWN: &str =
    "Echo Show 8 1st gen (crown) is untested: read docs/devices.md, then opt in with --untested-board";

/// Whether the untested models are taken too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::install) enum Boards {
    /// Only the tested models and builds: a fresh install without the opt-in.
    Tested,
    /// The untested models too: `--untested-board`, or acting on an install
    /// that already opted in (repair, update, rollback, uninstall).
    AndUntested,
}

/// The policy owner of a supported model and build; `property` reads one
/// trimmed Android property.
pub(super) fn supported(mut property: impl FnMut(&str) -> Result<String>, boards: Boards) -> Result<Owner> {
    let device = property("ro.product.device")?;
    for (model, key, value, owner) in SUPPORTED {
        if model == device && property(key)? == value {
            return Ok(owner);
        }
    }
    match UNTESTED.iter().find(|(model, _, _)| *model == device) {
        Some(&(_, owner, _)) if boards == Boards::AndUntested => Ok(owner),
        Some(&(_, _, refusal)) => Err(refusal),
        None => Err(UNSUPPORTED),
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::{Boards, Owner, UNSUPPORTED, UNTESTED_CHECKERS, UNTESTED_CROWN, supported};

    fn gate(device: &str, display: &str, incremental: &str) -> echo_boot::Result<Owner> {
        gate_boards(device, display, incremental, Boards::Tested)
    }

    fn gate_boards(device: &str, display: &str, incremental: &str, boards: Boards) -> echo_boot::Result<Owner> {
        supported(
            |key| {
                Ok(match key {
                    "ro.product.device" => device,
                    "ro.build.display.id" => display,
                    "ro.build.version.incremental" => incremental,
                    _ => return Err("unexpected property"),
                }
                .to_owned())
            },
            boards,
        )
    }

    #[test]
    fn t3_a2_device_install_gate_accepts_only_the_supported_model_builds() {
        for (device, display, incremental, expected) in [
            ("athena", "PS75751.7809N", "", Ok(Owner::Vendor)),
            ("athena", "PS75741.7080N", "", Ok(Owner::Vendor)),
            ("cronos", "NS65751", "0013759593604", Ok(Owner::BootImage)),
            ("cronos", "", "0013222532484", Ok(Owner::BootImage)),
            // A build is accepted only with its own model and property.
            ("athena", "NS65751", "0013759593604", Err(UNSUPPORTED)),
            ("cronos", "PS75751.7809N", "", Err(UNSUPPORTED)),
            ("cronos", "0013759593604", "0013759593605", Err(UNSUPPORTED)),
            ("checkers", "", "0013759593604", Err(UNTESTED_CHECKERS)),
            ("crown", "NS6570", "", Err(UNTESTED_CROWN)),
            ("hypnos", "", "", Err(UNSUPPORTED)),
            ("", "PS75751.7809N", "", Err(UNSUPPORTED)),
        ] {
            assert_eq!(
                gate(device, display, incremental),
                expected,
                "{device} {display} {incremental}"
            );
        }
    }

    #[test]
    fn t3_a2_device_install_gate_takes_the_untested_models_only_when_opted_in() {
        for boards in [Boards::Tested, Boards::AndUntested] {
            assert_eq!(gate_boards("cronos", "", "0013222532484", boards), Ok(Owner::BootImage));
            assert_eq!(gate_boards("hypnos", "", "", boards), Err(UNSUPPORTED));
        }
        // Any firmware build: nobody has listed the 1st gen Shows' builds yet.
        assert_eq!(
            gate_boards("checkers", "", "1", Boards::AndUntested),
            Ok(Owner::BootImage)
        );
        assert_eq!(
            gate_boards("crown", "NS6570", "", Boards::AndUntested),
            Ok(Owner::BootImage)
        );
        assert!(UNTESTED_CHECKERS.contains("docs/devices.md") && UNTESTED_CROWN.contains("Echo Show 8 1st gen"));
    }
}
