//! Publish the live voice generation's timer owner to its paired route.
use crate::bridge_wake::cron::Timers;
use std::future::Future;
use tokio::sync::watch;

tokio::task_local! {
    static CURRENT: watch::Sender<Option<Timers>>;
}

pub struct ReminderOwner(watch::Sender<Option<Timers>>);

impl Drop for ReminderOwner {
    fn drop(&mut self) {
        self.0.send_replace(None);
    }
}

#[must_use]
pub fn bind(timers: &Timers) -> Option<ReminderOwner> {
    CURRENT
        .try_with(|slot| {
            slot.send_replace(Some(timers.clone()));
            ReminderOwner(slot.clone())
        })
        .ok()
}

#[must_use]
pub fn current() -> Option<Timers> {
    CURRENT.try_with(|slot| slot.borrow().clone()).ok().flatten()
}

pub async fn scope<T>(work: impl Future<Output = T>) -> T {
    CURRENT.scope(watch::Sender::new(None), work).await
}
