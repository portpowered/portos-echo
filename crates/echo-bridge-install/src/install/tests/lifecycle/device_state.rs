//! The device role's state directory is private data: uninstall keeps it, and
//! `--purge` removes it with `private/` and `home/`.
use super::*;

#[test]
fn t3_a2_device_lifecycle_uninstall_keeps_device_state_unless_purged() {
    for purge in [false, true] {
        let mut fixture = Fixture::new(true);
        assert_eq!(fixture.call(false), Ok("installed"));
        let state = format!("{START}/{}", layout::DEVICE_STATE);
        fixture.write(&format!("{state}/volume.music"), b"40\n");
        assert_eq!(
            action(&mut fixture, Action::Uninstall { purge }),
            Ok("reboot to finish retirement".to_owned())
        );
        boot_init(&mut fixture);
        assert_eq!(action(&mut fixture, Action::FinishRetirement), Ok("retired".to_owned()));
        check_retired_tree(&fixture, true, purge);
        assert_eq!(fixture.path(&state).exists(), !purge, "purge={purge}");
        // The fork's own state is never A2's to remove.
        assert!(fixture.path("data/local/hassmic/state/wake_word").exists());
    }
}
