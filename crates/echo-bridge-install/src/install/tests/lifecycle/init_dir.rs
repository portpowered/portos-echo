//! What Android init loads from `/system/etc/init` across a retirement.
use super::*;

#[test]
fn t3_a2_device_lifecycle_finish_hides_a_retiring_hook_left_where_init_loads_it() {
    for has_fork in [true, false] {
        let mut fixture = Fixture::new(has_fork);
        assert_eq!(fixture.call(false), Ok("installed"));
        let operation = Action::Uninstall { purge: false };
        assert_eq!(
            action(&mut fixture, operation),
            Ok("reboot to finish retirement".to_owned())
        );
        // Releases up to 0.2.0 kept the retiring hook at the top level, and
        // only a fork install had the backup directory.
        let backup = fixture.path("system/etc/init/.portos-echo");
        fs::rename(
            backup.join("portos-echo.retiring"),
            fixture.path("system/etc/init/portos-echo.retiring"),
        )
        .unwrap();
        if !has_fork {
            fs::remove_dir(&backup).unwrap();
        }
        boot_init(&mut fixture);
        assert_eq!(
            action(&mut fixture, Action::FinishRetirement),
            Err("init loaded the retiring A2 hook; reboot again before finishing")
        );
        assert_eq!(init_files(&fixture), restored_init(has_fork));
        assert_eq!(fixture.host.mounts, (true, true));
        boot_init(&mut fixture);
        assert_eq!(action(&mut fixture, Action::FinishRetirement), Ok("retired".to_owned()));
        check_retired_tree(&fixture, has_fork, false);
    }
}

/// echo-setup resumes a retirement only when its command matches the pending
/// receipt, by these exact bytes (`install::a2::retirement::PROBE`).
#[test]
fn t3_a2_device_lifecycle_pending_retirement_receipt_matches_the_host_probe() {
    let head = r#""phase":"applying","operation":"#;
    for (operation, expected, tail) in [
        (Action::Uninstall { purge: false }, "uninstall", "}}}"),
        (Action::Uninstall { purge: true }, "uninstall", r#","purge":true}"#),
        (Action::Rollback, "rollback", "}}}"),
    ] {
        let mut fixture = Fixture::new(true);
        assert_eq!(fixture.call(false), Ok("installed"));
        assert_eq!(
            action(&mut fixture, operation),
            Ok("reboot to finish retirement".to_owned())
        );
        let receipt = fs::read_to_string(fixture.path(format!("{START}/bin/.install/receipt.json"))).unwrap();
        assert!(
            receipt.contains(&format!(r#"{head}"{expected}","in_flight":"retire","#)),
            "{receipt}"
        );
        assert!(receipt.ends_with(tail), "{receipt}");
    }
}

pub(super) fn restored_init(has_fork: bool) -> Vec<String> {
    if has_fork {
        vec!["hassmic.rc".to_owned()]
    } else {
        Vec::new()
    }
}

/// The files init parses at boot: every regular file directly in its
/// directory, whatever its name (AOSP `Parser::ParseConfigDir`), and nothing
/// in a subdirectory.
pub(super) fn init_files(fixture: &Fixture) -> Vec<String> {
    let mut names = fs::read_dir(fixture.path("system/etc/init"))
        .unwrap()
        .filter_map(|entry| {
            let entry = entry.unwrap();
            let file = entry.file_type().unwrap().is_file();
            file.then(|| entry.file_name().into_string().unwrap())
        })
        .collect::<Vec<_>>();
    names.sort();
    names
}

/// Boots the fake device: init runs exactly the A2 services its files declare,
/// and a running A2 supervisor takes over the Android effects.
pub(super) fn boot_init(fixture: &mut Fixture) {
    let declared = init_files(fixture)
        .into_iter()
        .map(|name| fs::read_to_string(fixture.path("system/etc/init").join(name)).unwrap())
        .collect::<String>();
    for name in ["portos_echo", "portos_echo_fw"] {
        if declared
            .lines()
            .any(|line| line.starts_with(&format!("service {name} ")))
        {
            fixture.host.services.insert(name, Service::Running);
        } else {
            fixture.host.services.remove(name);
        }
    }
    if fixture.host.services.contains_key("portos_echo") {
        super::boot_effects::take_over(fixture);
    }
}
