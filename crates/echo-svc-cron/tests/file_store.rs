//! The file that holds Echo's durable entries. The entries' own behaviour is
//! tested in portos-rs's `portos-cron`.
use echo_svc_cron::{Cron, CronError, Entry, FileStore, Kind, Limits, Scope, Store};
use jiff::Timestamp;
use std::{fs, io::Write as _, os::unix::fs::PermissionsExt as _};

fn entry(kind: Kind, scope: Scope) -> Entry {
    Entry {
        kind,
        scope,
        prompt: "Synthetic timer".into(),
        params: None,
        label: None,
    }
}

fn instant(seconds: i64) -> Timestamp {
    let Ok(timestamp) = Timestamp::from_second(seconds) else {
        unreachable!("invalid fixture timestamp at Unix second {seconds}")
    };
    timestamp
}

#[test]
fn restart_reloads_durable_drops_session() {
    let directory = tempfile::tempdir().unwrap();
    let store = || FileStore::new(directory.path());
    let mut cron = Cron::load(store(), Limits::default(), instant(0)).0;
    let id = cron
        .arm(entry(Kind::At(instant(600)), Scope::Durable), instant(0))
        .unwrap();
    cron.arm(entry(Kind::At(instant(300)), Scope::Session), instant(0))
        .unwrap();
    drop(cron);

    let mut restarted = Cron::load(store(), Limits::default(), instant(0)).0;
    assert_eq!(restarted.next_due(), Some(instant(600)));
    assert_eq!(restarted.take_due(instant(599)).len(), 0);
    let due = restarted.take_due(instant(600));
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].id, id);
    assert_eq!(due[0].prompt, "Synthetic timer");
    assert_eq!(Cron::load(store(), Limits::default(), instant(0)).0.next_due(), None);
}

#[test]
fn pre_claim_snapshot_reloads_and_settles_the_saved_alarm() {
    let directory = tempfile::tempdir().unwrap();
    let store = FileStore::new(directory.path());
    store
        .write(
            br#"{"version":1,"next_id":7,"entries":[{"id":"w_7","scope":"durable",
        "kind":{"type":"at","at":"1970-01-01T00:10:00Z"},"prompt":"Synthetic timer",
        "speak":true,"armed_at":"1970-01-01T00:00:00Z","armed_by":"runner",
        "next_due":"1970-01-01T00:10:00Z","fires":0,"revision":1}]}"#,
        )
        .unwrap();
    let (mut cron, missed) = Cron::load(FileStore::new(directory.path()), Limits::default(), instant(0));
    assert!(missed.is_empty());
    assert_eq!(cron.next_due(), Some(instant(600)));
    assert!(cron.try_claim_due(instant(599)).unwrap().0.is_none());
    let claim = cron.try_claim_due(instant(600)).unwrap().0.unwrap();
    assert_eq!(
        (
            claim.due.id.0.as_str(),
            claim.due.prompt.as_str(),
            claim.due.at,
            claim.attempt
        ),
        ("w_7", "Synthetic timer", instant(600), 1)
    );
    assert!(cron.settle_delivered(&claim.due.id).unwrap());
    let (reloaded, _) = Cron::load(store, Limits::default(), instant(600));
    assert!(reloaded.list().is_empty());
}

#[test]
fn torn_store_keeps_last_good() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("cron");
    let store = || FileStore::new(directory.path());
    let mut cron = Cron::load(store(), Limits::default(), instant(0)).0;
    let id = cron
        .arm(entry(Kind::At(instant(600)), Scope::Durable), instant(0))
        .unwrap();
    let complete = store().read().unwrap().unwrap();
    let mut temporary = tempfile::NamedTempFile::new_in(&path).unwrap();
    temporary.write_all(&complete[..complete.len() / 2]).unwrap();
    let (_file, _unpublished) = temporary.keep().unwrap();
    drop(cron);

    assert_eq!(store().read().unwrap(), Some(complete.clone()));
    let published = path.join("wakes.json");
    assert_eq!(fs::metadata(&published).unwrap().permissions().mode() & 0o777, 0o600);
    let mut restarted = Cron::load(store(), Limits::default(), instant(0)).0;
    let due = restarted.take_due(instant(600));
    assert_eq!(due.iter().map(|entry| &entry.id).collect::<Vec<_>>(), [&id]);

    let torn = &complete[..complete.len() / 2];
    fs::write(published, torn).unwrap();
    let (mut broken, missed) = Cron::load(store(), Limits::default(), instant(0));
    assert!(missed.is_empty());
    assert_eq!(broken.check_loaded(), Err(CronError::Store));
    assert_eq!(
        broken.arm(entry(Kind::At(instant(60)), Scope::Durable), instant(0)),
        Err(CronError::Store)
    );
    assert_eq!(store().read().unwrap().as_deref(), Some(torn));
}
