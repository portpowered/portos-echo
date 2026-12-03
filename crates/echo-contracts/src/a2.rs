//! Facts about released A2 device installs that the host and the device share.

/// SHA-256 of each released A2 init hook (`/system/etc/init/portos-echo.rc`)
/// whose install can never have run a stable release, so `echo-setup install`
/// may replace that release in place with the staged one.
///
/// These hooks exec `bin/boot` straight from the nosuid `/data` mount, which
/// the kernel refuses for the `su` domain transition. Their releases also run
/// the device role through a shell that resets its effective group, so the
/// supervisor's credential attestation fails before any core starts. Only add
/// a hook here when the same proof holds for it.
pub const REPAIRABLE_HOOK_SHA256: [&str; 1] = ["bae2c3850ed6737df730ce1f002e7a40fee0c84f0b6bf190812cf28ed1c9987e"];
