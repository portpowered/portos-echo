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

pub(super) const UNSUPPORTED: &str = "unsupported Echo model or firmware";

/// The policy owner of a supported model and build; `property` reads one
/// trimmed Android property.
pub(super) fn supported(mut property: impl FnMut(&str) -> Result<String>) -> Result<Owner> {
    let device = property("ro.product.device")?;
    for (model, key, value, owner) in SUPPORTED {
        if model == device && property(key)? == value {
            return Ok(owner);
        }
    }
    Err(UNSUPPORTED)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::{Owner, UNSUPPORTED, supported};

    fn gate(device: &str, display: &str, incremental: &str) -> echo_boot::Result<Owner> {
        supported(|key| {
            Ok(match key {
                "ro.product.device" => device,
                "ro.build.display.id" => display,
                "ro.build.version.incremental" => incremental,
                _ => return Err("unexpected property"),
            }
            .to_owned())
        })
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
            ("checkers", "", "0013759593604", Err(UNSUPPORTED)),
            ("", "PS75751.7809N", "", Err(UNSUPPORTED)),
        ] {
            assert_eq!(
                gate(device, display, incremental),
                expected,
                "{device} {display} {incremental}"
            );
        }
    }
}
