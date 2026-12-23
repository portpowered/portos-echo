//! Installer and supervisor layout shared by the A2 boot roles.

pub const ROOT: &str = "/data/local/echo";
pub const BIN: &str = "bin";
pub const BOOT: &str = "boot";
pub const NEXT: &str = "next";
pub const CURRENT: &str = "current";
pub const PREVIOUS: &str = "previous";
pub const SCREEN_APK: &str = "echo-screen.apk";
pub const BOOT_STATE: &str = ".boot";
pub const SELECTION: &str = "selection.json";
/// Beside the journal: the digest of the release boot last saw stabilize as
/// `current`, 64 lowercase hex bytes. A release named here has proven itself
/// on this Echo, so boot charges it no tries. A separate file keeps
/// `selection.json` readable by every older boot and installer (ADR 0039).
pub const PROVEN: &str = "proven.sha256";
pub const ALEXA_STATE: &str = "alexa.json";
pub const PRIVATE: &str = "private";
pub const CONFIG: &str = "bridge.toml";
pub const TRACE: &str = "bridge.trace";
pub const RUN: &str = "run";
pub const STOP: &str = "stop";
pub const FINISHED: &str = "finished";
pub const HOME: &str = "home";
/// The device role's private state, the embedded satellite's `HASSMIC_STATE`:
/// owned by the device uid, mode 0700. The launcher creates it as root.
pub const DEVICE_STATE: &str = "device-state";
/// The temporary name `bin/boot` is linked under before it replaces `boot`.
pub const BOOT_LINK: &str = ".boot.link";

/// The release names that may share one file. `boot` is a second hard link to
/// the release slot it was taken from, never a copy: one file per release on
/// the Echo (owner, 2026-12-02), while the supervisor that runs the
/// three-tries rollback stays a release that already ran rather than the
/// update under trial.
pub const RELEASE_LINKS: [&str; 3] = [BOOT, CURRENT, PREVIOUS];

/// Whether a release file named `name` with `links` hard links is allowed.
/// One link always is. Two are allowed only for a release name whose other
/// link is another release name in the same directory, which `same(other)`
/// reports. Any other count, or a second link elsewhere, is refused.
pub fn release_links_allowed(name: &str, links: u64, mut same: impl FnMut(&str) -> bool) -> bool {
    match links {
        1 => true,
        2 => RELEASE_LINKS.contains(&name) && RELEASE_LINKS.iter().any(|&other| other != name && same(other)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_may_share_its_file_only_with_another_release_name() {
        assert!(release_links_allowed(NEXT, 1, |_| false));
        assert!(release_links_allowed(BOOT, 2, |other| other == CURRENT));
        assert!(release_links_allowed(CURRENT, 2, |other| other == BOOT));
        assert!(release_links_allowed(PREVIOUS, 2, |other| other == BOOT));
        // The second link is elsewhere: no sibling has the same file.
        assert!(!release_links_allowed(BOOT, 2, |_| false));
        assert!(!release_links_allowed(CURRENT, 2, |other| other == CURRENT));
        // Only release names, and never a third link.
        assert!(!release_links_allowed(NEXT, 2, |_| true));
        assert!(!release_links_allowed(SCREEN_APK, 2, |_| true));
        assert!(!release_links_allowed(BOOT, 3, |_| true));
        assert!(!release_links_allowed(BOOT, 0, |_| true));
    }
}
