//! T3 device role state directory: created once as the device uid's, migrated
//! from the fork's state without overwriting, and safe on a fresh device.
use super::*;
use std::{
    fs, io,
    os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink},
};

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    fork: PathBuf,
    owner: (u32, u32),
}

impl Fixture {
    fn new() -> io::Result<Self> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("echo");
        fs::create_dir(&root)?;
        let fork = dir.path().join("hassmic/state");
        let owner = (rustix::process::getuid().as_raw(), rustix::process::getgid().as_raw());
        Ok(Self {
            _dir: dir,
            root,
            fork,
            owner,
        })
    }

    fn state(&self) -> PathBuf {
        self.root.join(layout::DEVICE_STATE)
    }

    fn prepare(&self) -> Result<Option<Copied>> {
        prepare(&self.root, &self.fork, self.owner)
    }

    fn fork_file(&self, name: &str, bytes: &[u8], mode: u32) -> io::Result<()> {
        let path = self.fork.join(name);
        fs::create_dir_all(path.parent().ok_or_else(|| io::Error::other("no parent"))?)?;
        // The fork's state as the fork leaves it, whatever the umask.
        fs::set_permissions(&self.fork, fs::Permissions::from_mode(0o700))?;
        fs::write(&path, bytes)?;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
    }
}

fn mode(path: &Path) -> io::Result<u32> {
    Ok(fs::symlink_metadata(path)?.mode() & 0o7777)
}

#[test]
fn t3_a2_device_state_copies_the_fork_state_once_and_never_overwrites() {
    let fixture = Fixture::new().unwrap();
    fixture.fork_file("volume.music", b"40\n", 0o600).unwrap();
    fixture
        .fork_file("screen_home", b"org.portos.echoscreen\n", 0o644)
        .unwrap();
    fixture.fork_file("mww/computer/model.tflite", b"model", 0o600).unwrap();
    fixture.fork_file(".volume.tmp", b"draft", 0o600).unwrap();
    symlink("/etc/passwd", fixture.fork.join("link")).unwrap();

    let copied = fixture.prepare().unwrap().unwrap();
    assert_eq!(
        copied,
        Copied {
            files: 3,
            bytes: 3 + 22 + 5,
            skipped: 2
        }
    );
    let state = fixture.state();
    assert_eq!(mode(&state).unwrap(), 0o700);
    assert_eq!(fs::read(state.join("volume.music")).unwrap(), b"40\n");
    assert_eq!(mode(&state.join("volume.music")).unwrap(), 0o600);
    assert_eq!(mode(&state.join("screen_home")).unwrap(), 0o644);
    assert_eq!(fs::read(state.join("mww/computer/model.tflite")).unwrap(), b"model");
    assert!(!state.join(".volume.tmp").exists());
    assert!(fs::symlink_metadata(state.join("link")).is_err());
    // A copy: the fork keeps its state for a rollback.
    assert_eq!(fs::read(fixture.fork.join("volume.music")).unwrap(), b"40\n");

    // Later launches keep A2's own state, whatever the fork's says.
    fs::write(state.join("volume.music"), b"55\n").unwrap();
    fixture.fork_file("volume.music", b"90\n", 0o600).unwrap();
    fixture.fork_file("sendspin.key", b"new", 0o600).unwrap();
    assert_eq!(fixture.prepare(), Ok(None));
    assert_eq!(fs::read(state.join("volume.music")).unwrap(), b"55\n");
    assert!(!state.join("sendspin.key").exists());
    assert_eq!(select(&fixture.root, &fixture.fork, fixture.owner), fixture.state());
}

#[test]
fn t3_a2_device_state_works_on_a_device_that_never_ran_the_fork() {
    let fixture = Fixture::new().unwrap();
    assert_eq!(fixture.prepare(), Ok(Some(Copied::default())));
    assert_eq!(mode(&fixture.state()).unwrap(), 0o700);
    assert_eq!(fs::read_dir(fixture.state()).unwrap().count(), 0);
    // Still empty without a fork: nothing to replace.
    assert_eq!(fixture.prepare(), Ok(None));

    // An empty directory takes the fork's state if it appears.
    fixture.fork_file("wake_word", b"computer-en-US\n", 0o600).unwrap();
    let copied = fixture.prepare().unwrap().unwrap();
    assert_eq!(copied.files, 1);
    assert_eq!(
        fs::read(fixture.state().join("wake_word")).unwrap(),
        b"computer-en-US\n"
    );
}

#[test]
fn t3_a2_device_state_restarts_an_interrupted_copy() {
    let fixture = Fixture::new().unwrap();
    let staging = fixture.root.join(".device-state.migrating");
    fs::create_dir_all(staging.join("mww")).unwrap();
    fs::write(staging.join("mww/partial"), b"half").unwrap();
    fixture.fork_file("volume", b"30\n", 0o600).unwrap();

    assert_eq!(fixture.prepare().unwrap().unwrap().files, 1);
    assert!(!staging.exists());
    assert_eq!(fs::read(fixture.state().join("volume")).unwrap(), b"30\n");
    assert!(!fixture.state().join("mww").exists());
}

#[test]
fn t3_a2_device_state_refuses_an_unsafe_directory_and_keeps_the_fork_path() {
    let fixture = Fixture::new().unwrap();
    fs::create_dir(fixture.state()).unwrap();
    fs::set_permissions(fixture.state(), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(fixture.prepare(), Err("unsafe device state directory"));
    assert_eq!(select(&fixture.root, &fixture.fork, fixture.owner), fixture.fork);

    fs::remove_dir(fixture.state()).unwrap();
    symlink(&fixture.fork, fixture.state()).unwrap();
    assert_eq!(fixture.prepare(), Err("unsafe device state directory"));
}

#[test]
fn t3_a2_device_state_skips_a_fork_state_others_can_write() {
    let fixture = Fixture::new().unwrap();
    fixture.fork_file("volume", b"30\n", 0o600).unwrap();
    fs::set_permissions(&fixture.fork, fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(fixture.prepare(), Ok(Some(Copied::default())));
    assert!(!fixture.state().join("volume").exists());
}
