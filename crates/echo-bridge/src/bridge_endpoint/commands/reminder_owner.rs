//! Publish the live voice generation's timer owner to its paired route.
use crate::bridge_wake::cron::Timers;
use std::future::Future;
use tokio::sync::watch;

tokio::task_local! {
    static CURRENT: watch::Sender<Option<Timers>>;
}

pub(crate) struct ReminderOwner(watch::Sender<Option<Timers>>);

impl Drop for ReminderOwner {
    fn drop(&mut self) {
        self.0.send_replace(None);
    }
}

pub(crate) fn bind(timers: &Timers) -> Option<ReminderOwner> {
    CURRENT
        .try_with(|slot| {
            slot.send_replace(Some(timers.clone()));
            ReminderOwner(slot.clone())
        })
        .ok()
}

pub(super) fn current() -> Option<Timers> {
    CURRENT.try_with(|slot| slot.borrow().clone()).ok().flatten()
}

pub(in crate::bridge_endpoint) async fn scope<T>(work: impl Future<Output = T>) -> T {
    CURRENT.scope(watch::Sender::new(None), work).await
}
