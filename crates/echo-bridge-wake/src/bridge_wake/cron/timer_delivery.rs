use super::{Claimed, Cron, CronError, FileStore, Schedule, Scope, Timers, WakeInbox, record_missed};
use crate::bridge_wake::{Settlement, WakeId, WakeRefused};
use jiff::Timestamp;
use serde_json::json;
use tokio::{
    sync::oneshot,
    time::{Duration, Instant},
};

enum Outcome {
    Delivered,
    Refused,
    Retry(Timestamp),
    Exhausted,
}

pub(super) struct PendingSettlement {
    outcome: Outcome,
    pub(super) retry_at: Instant,
    // Releasing this sender lets a finished voice run leave the generation.
    _settling: oneshot::Sender<()>,
}

impl Timers {
    pub(super) fn claim_due(&self, schedule: &mut Schedule, now: Timestamp) -> Result<Option<Claimed>, CronError> {
        loop {
            if schedule.deferred_due.is_none() {
                let (claim, missed) = schedule.cron.try_claim_due(now)?;
                record_missed(self.0.trace.clone(), missed);
                schedule.deferred_due = claim;
            }
            let Some(claim) = &schedule.deferred_due else {
                return Ok(None);
            };
            // Preserve the existing settle-before-dispatch behavior for schedules, watches and loops.
            if durable_timer(claim) {
                schedule.claimed_timers.insert(claim.due.id.clone(), None);
                return Ok(schedule.deferred_due.take());
            }
            if schedule.cron.settle_delivered(&claim.due.id)? {
                return Ok(schedule.deferred_due.take());
            }
            schedule.deferred_due = None;
        }
    }

    pub(super) async fn deliver(&self, inbox: &WakeInbox, claim: Claimed) {
        let durable = durable_timer(&claim);
        let id = claim.due.id.clone();
        let wake = self.wake(claim.due);
        if !durable {
            if let Some(wake) = wake {
                let _ = inbox.post(wake).await;
            }
            return;
        }
        let (settling, settled) = oneshot::channel();
        let outcome = match wake {
            Some(wake) => inbox.post_claimed(wake, settled).await,
            None => Err(WakeRefused::NoSession),
        };
        let _ = self.modify(|schedule, wall, now| {
            let outcome = match outcome {
                Ok(Settlement::Delivered) => Outcome::Delivered,
                Err(WakeRefused::NotReady) => self.failed_start(claim.attempt, wall),
                _ => Outcome::Refused,
            };
            if self.settle_timer(&mut schedule.cron, &id, &outcome).is_err() {
                schedule.claimed_timers.insert(
                    id,
                    Some(PendingSettlement {
                        outcome,
                        retry_at: now + Duration::from_secs(1),
                        _settling: settling,
                    }),
                );
                self.record_store_failed("settle");
            } else {
                schedule.claimed_timers.remove(&id);
            }
            Ok(())
        });
    }

    fn failed_start(&self, attempt: u32, failed_at: Timestamp) -> Outcome {
        let _ = self
            .0
            .trace
            .clone()
            .record("wake.start_failed", None, json!({"origin":"timer", "attempt":attempt}));
        attempt
            .checked_sub(1)
            .and_then(|index| [10, 30, 60].get(index as usize))
            .and_then(|seconds| failed_at.checked_add(Duration::from_secs(*seconds)).ok())
            .map_or(Outcome::Exhausted, Outcome::Retry)
    }

    fn settle_timer(&self, cron: &mut Cron<FileStore>, id: &WakeId, outcome: &Outcome) -> Result<(), CronError> {
        let settled = match *outcome {
            Outcome::Delivered => cron.settle_delivered(id),
            Outcome::Retry(at) => cron.retry_claim(id, at),
            Outcome::Refused | Outcome::Exhausted => cron.abandon_claim(id),
        }?;
        if settled && matches!(outcome, Outcome::Exhausted) {
            let _ =
                self.0
                    .trace
                    .clone()
                    .record("wake.dropped", None, json!({"origin":"timer", "reason":"start_failed"}));
        }
        Ok(())
    }

    pub(super) fn flush_timer_settlements(&self, schedule: &mut Schedule, now: Instant) {
        schedule.claimed_timers.retain(|id, pending| {
            let Some(pending) = pending.as_mut().filter(|pending| now >= pending.retry_at) else {
                return true;
            };
            if self.settle_timer(&mut schedule.cron, id, &pending.outcome).is_ok() {
                return false;
            }
            pending.retry_at = now + Duration::from_secs(1);
            self.record_store_failed("settle");
            true
        });
    }

    pub(super) fn record_store_failed(&self, operation: &str) {
        let _ = self
            .0
            .trace
            .clone()
            .record("wake.store_failed", None, json!({"operation":operation}));
    }
}

fn durable_timer(claim: &Claimed) -> bool {
    claim.due.kind == "timer" && claim.due.scope == Scope::Durable
}
