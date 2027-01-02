use super::*;

#[test]
fn screen_updates_keep_a_verified_fallback_and_only_report_success_after_boot() {
    use transaction::lifecycle::{from_screen, screen_status};
    let first = apk_signer_fixture(1, b"first screen");
    let mut fixture = Fixture::new(false);
    fs::remove_file(fixture.path(format!("{START}/bin/next"))).unwrap();
    stage_c1(&fixture, "0.2.0", &first);
    assert_eq!(fixture.call_staged(false, true), Ok("installed"));
    seed_selection(fixture.root.path(), "current", false, 0);
    fixture.write("installed-screen.apk", &first);
    let before = slot_bytes(&fixture, "current");
    stage_c1(&fixture, "0.2.1", &apk_signer_fixture(1, b"new screen"));
    let stage = "/data/local/stage";
    let root = files(fixture.root.path());
    let metadata = |version: &str| {
        serde_json::from_value(serde_json::json!({
            "version":version,"bytes":4,"sha256":"a".repeat(64),"signature":"00"
        }))
        .unwrap()
    };
    for (version, reason) in [
        ("0.1.9", "version_changed"),
        ("0.2.0", "version_changed"),
        ("0.2.2", "incompatible"),
    ] {
        assert_eq!(
            from_screen(&root, &mut fixture.host, stage, &metadata(version)),
            Err(reason)
        );
        assert_eq!(slot_bytes(&fixture, "current"), before);
    }
    seed_selection(fixture.root.path(), "current", true, 1);
    assert_eq!(
        from_screen(&root, &mut fixture.host, stage, &metadata("0.2.1")),
        Err("busy")
    );
    seed_selection(fixture.root.path(), "current", false, 0);
    from_screen(&root, &mut fixture.host, stage, &metadata("0.2.1")).unwrap();
    assert_eq!(slot_bytes(&fixture, "previous"), before);
    assert!(
        !root
            .path(layout::ROOT)
            .join(layout::PRIVATE)
            .join(layout::RUN)
            .join(layout::STOP)
            .exists()
    );
    assert_eq!(screen_status(&root).unwrap().phase, "restarting");
    seed_selection(fixture.root.path(), "current", false, 0);
    let status = screen_status(&root).unwrap();
    assert_eq!(status.installed.as_deref(), Some("0.2.1"));
    assert_eq!(status.phase, "updated");
    seed_selection(fixture.root.path(), "previous", false, 3);
    let status = screen_status(&root).unwrap();
    assert_eq!(status.installed.as_deref(), Some("0.2.0"));
    assert_eq!(status.phase, "rolled_back");
}
