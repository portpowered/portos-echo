//! A2 on a model whose root boot image owns the policy (cronos):
//! the installer verifies the live policy, writes no policy file, never
//! touches /vendor, and leaves the policy alone on rollback and retirement.
use super::*;

/// The rules the fork's root boot image leaves in the live cronos policy.
pub(in crate::install) const BOOT_IMAGE_RULES: &str = "\
permissive adbd
type su { mlstrustedsubject domain }
type hassmic { mlstrustedsubject netdomain appdomain domain }
allow init su process { transition noatsecure siginh rlimitinh }
allow su hassmic process { dyntransition transition siginh rlimitinh noatsecure }
allow hassmic hassmic_data_file file { read write open }
";
const LIVE: &str = "sys/fs/selinux/policy";

fn boot_image(has_fork: bool, live: &str) -> Fixture {
    let mut fixture = Fixture::new(has_fork);
    fs::remove_dir_all(fixture.path("vendor")).unwrap();
    fixture.write(LIVE, live.as_bytes());
    fixture.host.policy_owner = policy::Owner::BootImage;
    fixture
}

/// The live policy is unchanged, and nothing of A2 ever existed under /vendor.
fn check_policy_untouched(fixture: &Fixture) {
    assert_eq!(fs::read_to_string(fixture.path(LIVE)).unwrap(), BOOT_IMAGE_RULES);
    assert!(!fixture.path("vendor").exists());
    assert_eq!(fixture.host.rules, Vec::<String>::new());
    assert!(!fixture.host.calls.iter().any(|call| call.contains("vendor")));
}

#[test]
fn t3_a2_device_install_boot_image_policy_verifies_live_and_writes_none() {
    let mut fixture = boot_image(false, BOOT_IMAGE_RULES);
    assert_eq!(fixture.call(false), Ok("installed"));
    assert_eq!(
        fixture.host.calls,
        ["policy", "mount system false", "mount system true"]
    );
    check_policy_untouched(&fixture);
    let receipt = fs::read_to_string(fixture.path(format!("{START}/bin/.install/receipt.json"))).unwrap();
    // Before `fork`, so the host's retirement probe still matches the tail.
    assert!(
        receipt.contains(r#""previous_release":null,"policy":"boot_image","fork":"#),
        "{receipt}"
    );
    fixture.host.calls.clear();
    assert_eq!(fixture.call(false), Ok("unchanged"));
    assert_eq!(fixture.host.calls, Vec::<String>::new());
}

#[test]
fn t3_a2_device_install_boot_image_policy_refuses_missing_rules_before_any_effect() {
    let without_entry = BOOT_IMAGE_RULES.replace("{ dyntransition transition", "{ transition");
    let mut fixture = boot_image(false, &without_entry);
    let before = snapshot(fixture.root.path());
    assert_eq!(
        fixture.call(false),
        Err("live SELinux policy lacks the hassmic domain; flash the root boot image built with the hassmic policy")
    );
    assert_eq!(snapshot(fixture.root.path()), before);
    assert_eq!(fixture.host.calls, ["policy"]);
}

#[test]
fn t3_a2_device_install_boot_image_policy_rolls_back_each_failed_step() {
    for step in [Step::Policy, Step::InitHook, Step::Mounts] {
        let mut fixture = boot_image(true, BOOT_IMAGE_RULES);
        let before = snapshot(fixture.root.path());
        fixture.host.fail = Some(step);
        assert_eq!(fixture.call(false), Err("seeded install failure"), "{step:?}");
        assert_eq!(snapshot(fixture.root.path()), before, "{step:?}");
        assert!(fixture.host.mounts.0, "{step:?}");
        check_policy_untouched(&fixture);
    }
}

#[test]
fn t3_a2_device_lifecycle_boot_image_policy_survives_rotation_and_retirement() {
    for (has_fork, handback) in [(false, false), (true, true), (true, false)] {
        let mut fixture = boot_image(has_fork, BOOT_IMAGE_RULES);
        assert_eq!(fixture.call(false), Ok("installed"));
        seed_selection(fixture.root.path(), "current", false, 0);
        stage_upgrade(&fixture, "0.2.1");
        let update = Action::Update("/data/local/stage");
        assert_eq!(action(&mut fixture, update), Ok("parked 0.2.1".to_owned()));
        Lifecycle::resume(&mut fixture.host, &files(fixture.root.path())).unwrap();
        assert_eq!(action(&mut fixture, Action::Rollback), Ok("parked 0.2.0".to_owned()));
        Lifecycle::resume(&mut fixture.host, &files(fixture.root.path())).unwrap();
        let retire = if handback {
            Action::Rollback
        } else {
            Action::Uninstall { purge: true }
        };
        assert_eq!(
            action(&mut fixture, retire),
            Ok("reboot to finish retirement".to_owned())
        );
        boot_init(&mut fixture);
        assert_eq!(action(&mut fixture, Action::FinishRetirement), Ok("retired".to_owned()));
        assert!(!fixture.path(format!("{START}/bin/.install")).exists());
        assert_eq!(init_files(&fixture), restored_init(has_fork));
        assert!(fixture.host.mounts.0);
        check_policy_untouched(&fixture);
    }
}

#[test]
fn t3_a2_device_lifecycle_boot_image_receipt_refuses_another_policy_owner() {
    let mut fixture = boot_image(false, BOOT_IMAGE_RULES);
    assert_eq!(fixture.call(false), Ok("installed"));
    fixture.host.policy_owner = policy::Owner::Vendor;
    let before = snapshot(fixture.root.path());
    assert_eq!(
        action(&mut fixture, Action::Uninstall { purge: false }),
        Err("install receipt names another policy owner")
    );
    assert_eq!(snapshot(fixture.root.path()), before);
}
