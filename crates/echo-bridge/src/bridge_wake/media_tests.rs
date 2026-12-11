use super::*;
use echo_screen_server::media::MediaReader;
use std::os::unix::fs::{PermissionsExt, symlink};

fn file(store: &MediaFiles, dir: &str, name: &str, bytes: u64, modified: Timestamp) -> PathBuf {
    let path = store.path(dir, name).file;
    store.directory(dir, true).unwrap();
    let file = File::create(&path).unwrap();
    file.set_len(bytes).unwrap();
    file.set_times(FileTimes::new().set_modified(modified)).unwrap();
    path
}

#[test]
fn resolve_refuses_escape() {
    let home = tempfile::tempdir().unwrap();
    let store = MediaFiles::new(home.path());
    let source = home.path().join("test.png");
    let png = b"\x89PNG\r\n\x1a\n";
    std::fs::write(&source, png).unwrap();
    let copied = store.save_image(&source).unwrap();
    assert_eq!(copied.url, "/media/images/test.png");
    assert_eq!(copied.file, home.path().join("media/images/test.png"));
    assert_eq!(store.resolve(&copied.url).as_ref(), Some(&copied.file));
    assert_eq!(
        std::fs::metadata(&copied.file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(store.read(&copied.url).as_deref(), Some(&png[..]));
    assert_eq!(
        store.save_image(&source).err().unwrap().kind(),
        io::ErrorKind::AlreadyExists
    );
    symlink("/etc/hosts", home.path().join("media/images/escape.png")).unwrap();
    symlink(home.path().join("media/images"), home.path().join("media/photos")).unwrap();
    for url in [
        "/media/images/../test.png",
        "/media/images/%2e%2e/test.png",
        "/media/images/escape.png",
        "/media/images/nested/test.png",
        "/media/photos/test.png",
    ] {
        assert_eq!(store.resolve(url), None, "{url}");
        assert_eq!(store.read(url), None, "{url}");
    }
}

#[test]
fn sweep_removes_older_than_24h() {
    let home = tempfile::tempdir().unwrap();
    let store = MediaFiles::new(home.path());
    let hour = Duration::from_secs(3600);
    let now = SystemTime::UNIX_EPOCH + hour * 25;
    let removed = file(&store, "photos", "old.jpg", 4, now - hour * 25);
    let retained = file(&store, "images", "new.png", 4, now - hour * 23);
    let boundary = file(&store, "photos", "boundary.jpg", 4, now - MAX_AGE);
    assert_eq!(store.sweep(now), SweepReport { removed: 1, bytes: 8 });
    assert!(!removed.exists());
    assert!(retained.is_file());
    assert!(boundary.is_file());
}

#[test]
fn sweep_caps_64_mib_oldest_first() {
    let home = tempfile::tempdir().unwrap();
    let store = MediaFiles::new(home.path());
    let oldest = SystemTime::UNIX_EPOCH;
    let newer = oldest + Duration::from_secs(1);
    let first = file(&store, "images", "first.png", 1, oldest);
    let second = file(&store, "photos", "second.jpg", 1, newer);
    let last = file(&store, "images", "last.png", CAPACITY - 1, newer);
    assert_eq!(
        store.sweep(newer),
        SweepReport {
            removed: 1,
            bytes: 67_108_864
        }
    );
    assert!(!first.exists());
    assert_eq!(std::fs::metadata(second).unwrap().len(), 1);
    assert_eq!(std::fs::metadata(last).unwrap().len(), 67_108_863);
}

#[tokio::test(start_paused = true)]
async fn media_tick_sweeps_at_each_minute() {
    let home = tempfile::tempdir().unwrap();
    let store = MediaFiles::new(home.path());
    let now = SystemTime::UNIX_EPOCH + MAX_AGE + Duration::from_secs(1);
    let calls = std::cell::Cell::new(0);
    let first = file(&store, "photos", "first.jpg", 4, SystemTime::UNIX_EPOCH);
    let mut ticker = Box::pin(sweep_on_tick(Some(store.clone()), || {
        calls.set(calls.get() + 1);
        now
    }));
    assert!(futures_util::poll!(&mut ticker).is_pending());
    tokio::time::advance(SWEEP_PERIOD - Duration::from_secs(1)).await;
    assert!(futures_util::poll!(&mut ticker).is_pending());
    assert_eq!(calls.get(), 0);
    assert!(first.is_file());
    tokio::time::advance(Duration::from_secs(1)).await;
    assert!(futures_util::poll!(&mut ticker).is_pending());
    assert_eq!(calls.get(), 1);
    while first.exists() {
        tokio::task::yield_now().await;
    }
    assert_eq!(store.read("/media/photos/first.jpg"), None);
    let second = file(&store, "images", "second.png", 4, SystemTime::UNIX_EPOCH);
    tokio::time::advance(SWEEP_PERIOD).await;
    while calls.get() == 1 {
        assert!(futures_util::poll!(&mut ticker).is_pending());
        tokio::task::yield_now().await;
    }
    assert_eq!(calls.get(), 2);
    while second.exists() {
        tokio::task::yield_now().await;
    }
    assert_eq!(store.read("/media/images/second.png"), None);
}

#[test]
fn sweep_reclaims_abandoned_media_but_preserves_active_write() {
    let home = tempfile::tempdir().unwrap();
    let store = MediaFiles::new(home.path());
    let now = SystemTime::UNIX_EPOCH + MAX_AGE;
    let photo = file(&store, "photos", ".media-0-0", CAPACITY, now);
    let image = file(&store, "images", ".media-0-1", 1, now);
    let retained = store.save_photo(b"keep", now).unwrap();
    let dir = store.directory("photos", false).unwrap();
    let mut active = Staged::new(&dir).unwrap();
    active.file.write_all(b"new").unwrap();

    assert_eq!(store.sweep(now), SweepReport { removed: 2, bytes: 4 });
    assert!(!photo.exists());
    assert!(!image.exists());
    assert_eq!(store.read(&retained.url).as_deref(), Some(&b"keep"[..]));
    active.commit("new.jpg").unwrap();
    drop(active);
    assert_eq!(store.read("/media/photos/new.jpg").as_deref(), Some(&b"new"[..]));
}
