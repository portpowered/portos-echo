use echo_svc_cron::{Cron, CronError, CronExpr, Entry, EntryEdit, Kind, Limits, Scope, Store, StoreError, WakeId};
use jiff::{Timestamp, Zoned, tz::TimeZone};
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

fn next(expr: &str, from: &str) -> String {
    CronExpr::parse(expr)
        .unwrap()
        .next_after(from.parse::<Zoned>().unwrap())
        .unwrap()
        .to_string()
}

#[test]
fn cron_every_weekday_7am_london() {
    assert_eq!(
        next("0 7 * * 1-5", "2026-03-06T08:00:00+00:00[Europe/London]"),
        "2026-03-09T07:00:00+00:00[Europe/London]"
    );
}

#[test]
fn cron_dst_gap_skips_to_next_valid() {
    let midnight = "2026-03-08T00:00:00-05:00[America/New_York]";
    for (expr, start, expected) in [
        ("30 1 * * *", midnight, "2026-03-08T01:30:00-05:00[America/New_York]"),
        (
            "30 1 * * *",
            "2026-03-08T01:31:00-05:00[America/New_York]",
            "2026-03-09T01:30:00-04:00[America/New_York]",
        ),
        ("30 2 * * *", midnight, "2026-03-09T02:30:00-04:00[America/New_York]"),
    ] {
        assert_eq!(next(expr, start), expected);
    }
}

#[test]
fn cron_dst_repeat_fires_once() {
    let zone = TimeZone::get("America/New_York").unwrap();
    let store = Memory::default();
    let mut cron = Cron::load(&store, Limits::default()).unwrap();
    let kind = Kind::Cron {
        expr: CronExpr::parse("30 1 * * *").unwrap(),
        tz: zone,
        max_fires: None,
        until: None,
    };
    let at = |time: &str| time.parse::<Timestamp>().unwrap();
    let early = at("2026-11-01T05:30:00Z");
    let late = at("2026-11-01T06:30:00Z");
    let id = cron
        .arm(entry(kind, Scope::Durable), at("2026-11-01T04:00:00Z"))
        .unwrap();
    assert_eq!(cron.next_due(), Some(early));
    let due = cron.take_due(early).unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!((due[0].id.clone(), due[0].at), (id, early));
    assert!(cron.take_due(late).unwrap().is_empty());
    assert_eq!(cron.next_due(), Some(at("2026-11-02T06:30:00Z")));
}

#[test]
fn cron_expr_rejects() {
    for bad in ["0 0 0 * * *", "61 * * * *", "*/0 * * * *", "0 0 * * 6-2", "0 0 * * 1,"] {
        assert!(matches!(CronExpr::parse(bad), Err(CronError::BadExpr(_))), "{bad}");
    }
    assert_eq!(
        next(
            "10,30-40/5 8 * JAN,MAR MON-FRI",
            "2026-03-06T08:30:01+00:00[Europe/London]"
        ),
        "2026-03-06T08:35:00+00:00[Europe/London]"
    );
}

#[test]
fn recurring_schedule_respects_bounds_without_replaying_missed_matches() {
    for (max_fires, until) in [(Some(2), None), (None, Some(instant(240)))] {
        let store = Memory::default();
        let mut cron = Cron::load(&store, Limits::default()).unwrap();
        let kind = Kind::Cron {
            expr: CronExpr::parse("* * * * *").unwrap(),
            tz: TimeZone::UTC,
            max_fires,
            until,
        };
        let id = cron.arm(entry(kind, Scope::Durable), instant(0)).unwrap();
        let due = cron.take_due(instant(195)).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!((&due[0].id, due[0].at), (&id, instant(60)));
        assert_eq!(cron.next_due(), Some(instant(240)));
        assert_eq!(cron.take_due(instant(240)).unwrap().len(), 1);
        assert_eq!(cron.next_due(), None);
        assert!(cron.take_due(instant(300)).unwrap().is_empty());
    }
}

#[test]
fn failed_edit_and_cancel_keep_the_last_good_entry() {
    let store = Memory::default();
    let mut cron = Cron::load(&store, Limits::default()).unwrap();
    let id = cron
        .arm(entry(Kind::At(instant(60)), Scope::Durable), instant(0))
        .unwrap();
    let before = (&store).read().unwrap();
    store.refused.set(true);
    let edit = EntryEdit {
        prompt: Some("Uncommitted prompt".into()),
        label: None,
        params: None,
    };
    assert_eq!(cron.update(&id, edit), Err(CronError::Store));
    assert_eq!(cron.cancel(&id), Err(CronError::Store));
    assert_eq!((&store).read().unwrap(), before);
    assert_eq!(cron.next_due(), Some(instant(60)));
    store.refused.set(false);
    assert_eq!(cron.take_due(instant(60)).unwrap()[0].prompt, "Synthetic timer");
}
