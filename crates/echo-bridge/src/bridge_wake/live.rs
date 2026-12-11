//! One pending queue for the current run. Only its media owner can take work.
use super::{Wake, WakeRefused};
use crate::bridge_trace::Trace;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::sync::Notify;

const CAPACITY: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Settlement {
    Delivered,
    SessionEnded,
    Cancelled,
    Failed,
    Replaced,
}

type Receipt = Box<dyn FnOnce(Wake, Settlement) + Send>;

pub(crate) struct PendingWake {
    pub(crate) wake: Wake,
    trace: Option<Trace>,
    run: Option<String>,
    receipt: Option<Receipt>,
}

impl PendingWake {
    pub(crate) fn new(wake: Wake, mut trace: Option<Trace>, receipt: Option<Receipt>) -> Self {
        let run = trace.as_ref().and_then(|trace| trace.current_run().ok().flatten());
        if let Some(trace) = &mut trace {
            let _ = trace.record(
                "wake.received",
                run.as_deref(),
                json!({"origin":wake.origin.name(),"mode":wake.mode.name()}),
            );
        }
        Self {
            wake,
            trace,
            run,
            receipt,
        }
    }

    pub(crate) fn settle(mut self, outcome: Settlement) {
        let reason = match outcome {
            Settlement::Delivered => None,
            Settlement::SessionEnded | Settlement::Cancelled => Some("session_ended"),
            Settlement::Failed => Some("provider_failed"),
            Settlement::Replaced => Some("coalesced"),
        };
        if let Some(reason) = reason {
            self.record("wake.dropped", json!({"reason":reason}));
        } else {
            self.record("wake.delivered", json!({"via":"inject"}));
        }
        self.resolve(outcome);
    }

    pub(crate) fn resolve(self, outcome: Settlement) {
        if let Some(receipt) = self.receipt {
            receipt(self.wake, outcome);
        }
    }

    pub(crate) fn record(&mut self, event: &str, mut fields: Value) {
        if let Some(trace) = &mut self.trace {
            fields["origin"] = json!(self.wake.origin.name());
            let _ = trace.record(event, self.run.as_deref(), fields);
        }
    }
}

#[derive(Default)]
struct Queue {
    owner: Option<Arc<()>>,
    pending: VecDeque<PendingWake>,
}

#[derive(Clone, Default)]
pub(crate) struct LiveWakes {
    queue: Arc<Mutex<Queue>>,
    ready: Arc<Notify>,
}

impl LiveWakes {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn enqueue(&self, pending: PendingWake) -> Result<(), (WakeRefused, Box<PendingWake>)> {
        let mut queue = self.queue();
        if queue.owner.is_none() {
            return Err((WakeRefused::NoSession, Box::new(pending)));
        }
        let replaced = pending.wake.loop_id.as_ref().and_then(|id| {
            queue
                .pending
                .iter_mut()
                .find(|older| older.wake.loop_id.as_ref() == Some(id))
        });
        let replaced = if let Some(older) = replaced {
            Some(std::mem::replace(older, pending))
        } else {
            if queue.pending.len() == CAPACITY {
                return Err((WakeRefused::Busy, Box::new(pending)));
            }
            queue.pending.push_back(pending);
            None
        };
        drop(queue);
        self.ready.notify_one();
        if let Some(older) = replaced {
            older.settle(Settlement::Replaced);
        }
        Ok(())
    }
}

pub(crate) struct CallInbox {
    live: LiveWakes,
    owner: Arc<()>,
}

impl CallInbox {
    pub(crate) fn new(live: LiveWakes) -> Self {
        Self {
            live,
            owner: Arc::new(()),
        }
    }

    pub(crate) fn bind(&mut self, open: bool) {
        let mut queue = self.live.queue();
        if self.owns(&queue) == open {
            return;
        }
        queue.owner = open.then(|| self.owner.clone());
        let retired = std::mem::take(&mut queue.pending);
        drop(queue);
        for wake in retired {
            wake.settle(Settlement::SessionEnded);
        }
    }

    fn owns(&self, queue: &Queue) -> bool {
        queue
            .owner
            .as_ref()
            .is_some_and(|owner| Arc::ptr_eq(owner, &self.owner))
    }

    pub(crate) fn pending(&self) -> bool {
        pending(&self.live, &self.owner)
    }

    pub(crate) fn ready(&self) -> impl Future<Output = ()> + use<> {
        let live = self.live.clone();
        let owner = self.owner.clone();
        async move {
            loop {
                let ready = live.ready.notified();
                if pending(&live, &owner) {
                    return;
                }
                ready.await;
            }
        }
    }

    pub(crate) fn take(&self) -> Option<PendingWake> {
        let mut queue = self.live.queue();
        self.owns(&queue).then(|| queue.pending.pop_front()).flatten()
    }

    #[cfg(test)]
    pub(crate) async fn recv(&mut self) -> PendingWake {
        self.ready().await;
        self.take().unwrap()
    }
}

fn pending(live: &LiveWakes, owner: &Arc<()>) -> bool {
    let queue = live.queue();
    queue.owner.as_ref().is_some_and(|bound| Arc::ptr_eq(bound, owner)) && !queue.pending.is_empty()
}

impl Drop for CallInbox {
    fn drop(&mut self) {
        self.bind(false);
    }
}
