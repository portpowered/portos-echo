//! The boot role's reversible Android effects across a retirement: the A2
//! takeover turns off the fork's HOME app and journals it, and the installer's
//! `restore-alexa` turns it back on from that journal.
use echo_boot::alexa::{Journal, LEGACY_HOME, PackageState};

use super::*;

/// The fake Android package manager's record that the fork's HOME is off.
const HOME_DISABLED: &str = "android-home-disabled";
/// The fake Android's record that it has not yet saved the HOME app's restored state to disk.
const HOME_UNSAVED: &str = "android-home-unsaved";

fn journal(root: &Path) -> PathBuf {
    root.join(START)
        .join(layout::BIN)
        .join(layout::BOOT_STATE)
        .join(layout::ALEXA_STATE)
}

fn saved(path: &Path) -> Result<Journal> {
    match fs::read(path) {
        Ok(bytes) => Journal::decode(&bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Journal::default()),
        Err(_) => Err("read Alexa journal fixture"),
    }
}

/// The A2 boot role's device preparation at boot: it disables the fork's
/// HOME app, when the fork installed one, and journals its state first.
pub(super) fn take_over(fixture: &Fixture) {
    let path = journal(fixture.root.path());
    let mut journal = saved(&path).unwrap();
    if fixture.host.fork && !home_disabled(fixture) {
        journal
            .packages
            .entry(LEGACY_HOME.to_owned())
            .or_insert(PackageState::Default);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, journal.encode().unwrap()).unwrap();
        fixture.write(HOME_DISABLED, b"");
    }
}

/// `__boot-launch restore-alexa`: re-enables what the journal records and
/// drops each entry once Android has saved it, failing while it has not.
pub(super) fn restore(host: &mut Fake, files: &Files<'_>) -> Result<()> {
    host.calls.push("restored boot effects".to_owned());
    let path = journal(files.root);
    let mut journal = saved(&path)?;
    if journal.packages.contains_key(LEGACY_HOME) {
        files::remove(&files.root.join(HOME_DISABLED))?;
        if files.root.join(HOME_UNSAVED).exists() {
            return Err("Alexa restore incomplete");
        }
        journal.packages.remove(LEGACY_HOME);
        fs::write(&path, journal.encode()?).map_err(|_| "write Alexa journal fixture")?;
    }
    Ok(())
}

/// Retirement ran `restore-alexa`, and the fork's HOME app is on.
pub(super) fn check_restored(fixture: &Fixture) {
    assert!(fixture.host.calls.contains(&"restored boot effects".to_owned()));
    assert!(!home_disabled(fixture));
}

fn home_disabled(fixture: &Fixture) -> bool {
    fixture.path(HOME_DISABLED).exists()
}

#[test]
fn t3_a2_device_lifecycle_retirement_turns_the_fork_home_back_on() {
    let mut fixture = Fixture::new(true);
    assert_eq!(fixture.call(false), Ok("installed"));
    boot_init(&mut fixture);
    assert!(home_disabled(&fixture));
    assert_eq!(
        action(&mut fixture, Action::Uninstall { purge: false }),
        Ok("reboot to finish retirement".to_owned())
    );
    assert!(!home_disabled(&fixture));
    // A boot between the halves that still ran A2 (a retiring hook init
    // loaded) turned it off again; finishing deletes the journal.
    take_over(&fixture);
    boot_init(&mut fixture);
    assert_eq!(action(&mut fixture, Action::FinishRetirement), Ok("retired".to_owned()));
    check_retired_tree(&fixture, true, false);
}

#[test]
fn t3_a2_device_lifecycle_retirement_keeps_the_journal_until_the_home_restore_is_saved() {
    let mut fixture = Fixture::new(true);
    assert_eq!(fixture.call(false), Ok("installed"));
    boot_init(&mut fixture);
    // Android has not yet written the re-enabled HOME app to disk, or the restore was cut short at its deadline: a
    // reboot now would lose it. The first half still reboots to retire, and finishing stops before cleanup deletes
    // the journal, and can run again.
    fixture.write(HOME_UNSAVED, b"");
    assert_eq!(
        action(&mut fixture, Action::Uninstall { purge: false }),
        Ok("reboot to finish retirement".to_owned())
    );
    take_over(&fixture);
    boot_init(&mut fixture);
    assert_eq!(
        action(&mut fixture, Action::FinishRetirement),
        Err("Alexa restore incomplete")
    );
    let path = journal(fixture.root.path());
    assert!(saved(&path).unwrap().packages.get(LEGACY_HOME) == Some(&PackageState::Default));
    fs::remove_file(fixture.path(HOME_UNSAVED)).unwrap();
    assert_eq!(action(&mut fixture, Action::FinishRetirement), Ok("retired".to_owned()));
    check_retired_tree(&fixture, true, false);
}
