use echo_svc_cron::{Cron, CronError, Entry, Kind, Limits, Scope, Store, StoreError, WakeId};
use jiff::Timestamp;
use std::{
    cell::{Cell, RefCell},
    time::Duration,
};

#[derive(Default)]
struct Memory {
    bytes: RefCell<Option<Vec<u8>>>,
    refused: Cell<bool>,
}

impl Store for &Memory {
    fn read(&self) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self.bytes.borrow().clone())
    }

    fn write(&self, bytes: &[u8]) -> Result<(), StoreError> {
        if self.refused.get() {
            return Err(StoreError);
        }
        self.bytes.replace(Some(bytes.to_vec()));
        Ok(())
    }
}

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
    Timestamp::from_second(seconds).unwrap()
}

#[test]
fn in_seconds_fires_once_at_due() {
    let store = Memory::default();
    let mut cron = Cron::load(&store, Limits::default()).unwrap();
    let id = cron
        .arm(entry(Kind::At(instant(600)), Scope::Durable), instant(0))
        .unwrap();
    assert_eq!(id, WakeId("w_1".into()));
    assert_eq!(cron.next_due(), Some(instant(600)));
    assert_eq!(cron.take_due(instant(599)).unwrap().len(), 0);
    let due = cron.take_due(instant(600)).unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].id, id);
    assert_eq!(due[0].prompt, "Synthetic timer");
    assert_eq!(due[0].at, instant(600));
    assert_eq!(cron.take_due(instant(601)).unwrap().len(), 0);
    assert_eq!(cron.next_due(), None);
}

#[test]
fn period_below_5s_refused() {
    let store = Memory::default();
    let mut cron = Cron::load(&store, Limits::default()).unwrap();
    let repeating = |period| {
        entry(
            Kind::Every {
                period: Duration::from_secs(period),
                max_fires: None,
                until: None,
            },
            Scope::Session,
        )
    };
    assert_eq!(cron.arm(repeating(4), instant(0)), Err(CronError::PeriodTooShort));
    assert_eq!(cron.next_due(), None);
    assert_eq!(cron.arm(repeating(5), instant(0)), Ok(WakeId("w_1".into())));
    assert_eq!(cron.next_due(), Some(instant(5)));
}

fn capped(scope: Scope, limit: u32) {
    let store = Memory::default();
    let mut cron = Cron::load(&store, Limits::default()).unwrap();
    for index in 1..=limit {
        assert_eq!(
            cron.arm(entry(Kind::At(instant(90)), scope), instant(0)),
            Ok(WakeId(format!("w_{index}")))
        );
    }
    assert_eq!(
        cron.arm(entry(Kind::At(instant(60)), scope), instant(0)),
        Err(CronError::TooMany)
    );
    assert_eq!(cron.next_due(), Some(instant(90)));
    assert_eq!(cron.take_due(instant(90)).unwrap().len(), limit as usize);
}

#[test]
fn thirty_third_durable_refused() {
    capped(Scope::Durable, 32);
}

#[test]
fn ninth_session_refused() {
    capped(Scope::Session, 8);
}

#[test]
fn cancel_session_keeps_durable() {
    let store = Memory::default();
    let mut cron = Cron::load(&store, Limits::default()).unwrap();
    let durable = cron
        .arm(entry(Kind::At(instant(8)), Scope::Durable), instant(0))
        .unwrap();
    cron.arm(entry(Kind::At(instant(1)), Scope::Session), instant(0))
        .unwrap();
    let before = (&store).read().unwrap();
    assert_eq!(cron.cancel_session(), 1);
    assert_eq!((&store).read().unwrap(), before);
    assert_eq!(cron.next_due(), Some(instant(8)));
    assert_eq!(cron.take_due(instant(8)).unwrap()[0].id, durable);
}

#[test]
fn failed_write_preserves_accepted_arm_and_sequence() {
    let store = Memory::default();
    let mut cron = Cron::load(&store, Limits::default()).unwrap();
    assert_eq!(
        cron.arm(entry(Kind::At(instant(7)), Scope::Durable), instant(0)),
        Ok(WakeId("w_1".into()))
    );
    let before = (&store).read().unwrap();
    store.refused.set(true);
    assert_eq!(
        cron.arm(entry(Kind::At(instant(2)), Scope::Durable), instant(0)),
        Err(CronError::Store)
    );
    assert_eq!(cron.take_due(instant(7)).err(), Some(CronError::Store));
    assert_eq!(cron.next_due(), Some(instant(7)));
    assert_eq!((&store).read().unwrap(), before);
    store.refused.set(false);
    assert_eq!(
        cron.arm(entry(Kind::At(instant(2)), Scope::Durable), instant(0)),
        Ok(WakeId("w_2".into()))
    );
}
