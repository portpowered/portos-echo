//! One pending queue for the current run. Only its media owner can take work.
use super::{Wake, WakeRefused};
use crate::bridge_trace::Trace;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::sync::Notify;
use tokio::{sync::watch, time::Instant};

const CAPACITY: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Settlement {
    Delivered,
    SessionEnded,
    Cancelled,
    Failed,
    Replaced,
}

pub(super) type Receipt = Box<dyn FnOnce(Wake, Settlement) + Send>;

pub enum WakeReply {
    None,
    Prompt(Option<LoopCapture>),
}

/// The capture authority of one armed loop, revoked when the scheduler retires it.
#[derive(Clone)]
pub struct LoopCapture {
    pub cap: Instant,
    pub lifetime: watch::Receiver<()>,
}

impl LoopCapture {
    #[must_use]
    pub fn active(&self) -> bool {
        Instant::now() < self.cap && self.lifetime.has_changed().is_ok()
    }
}

pub struct PendingWake {
    pub wake: Wake,
    pub(super) capture: Option<LoopCapture>,
    trace: Option<Trace>,
    run: Option<String>,
    receipt: Option<Receipt>,
}

impl PendingWake {
    fn is_screen_context(&self) -> bool {
        matches!(self.wake.origin, super::WakeOrigin::Screen) && !self.wake.speak
    }

    #[must_use]
    pub fn new(wake: Wake, mut trace: Option<Trace>, receipt: Option<Receipt>) -> Self {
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
            capture: None,
            trace,
            run,
            receipt,
        }
    }

    pub fn settle(mut self, outcome: Settlement) {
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

    pub fn resolve(self, outcome: Settlement) {
        if let Some(receipt) = self.receipt {
            receipt(self.wake, outcome);
        }
    }

    pub fn record(&mut self, event: &str, mut fields: Value) {
        if let Some(trace) = &mut self.trace {
            fields["origin"] = json!(self.wake.origin.name());
            if let Some(id) = &self.wake.loop_id {
                fields["id"] = json!(id.0);
            }
            let _ = trace.record(event, self.run.as_deref(), fields);
        }
    }
}

#[derive(Default)]
struct Queue {
    owner: Option<Arc<()>>,
    run: Option<Arc<()>>,
    pending: VecDeque<PendingWake>,
}

#[derive(Clone, Default)]
pub struct LiveWakes {
    queue: Arc<Mutex<Queue>>,
    ready: Arc<Notify>,
}

impl LiveWakes {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// # Errors
    /// No call is bound; the wake is handed back.
    pub fn enqueue(&self, pending: PendingWake) -> Result<(), (WakeRefused, Box<PendingWake>)> {
        self.enqueue_for(pending, None)
    }

    /// # Errors
    /// No call is bound, or `run` is not the bound call; the wake is handed back.
    pub fn enqueue_for(
        &self,
        pending: PendingWake,
        run: Option<&Arc<()>>,
    ) -> Result<(), (WakeRefused, Box<PendingWake>)> {
        let mut queue = self.queue();
        if queue.owner.is_none() || run.is_some_and(|run| !queue.matches_run(run)) {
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
        self.ready.notify_waiters();
        if let Some(older) = replaced {
            older.settle(Settlement::Replaced);
        }
        Ok(())
    }

    pub(super) fn discard_loop(&self, run: &Arc<()>, id: &super::WakeId) {
        let mut queue = self.queue();
        if !queue.matches_run(run) {
            return;
        }
        let index = queue
            .pending
            .iter()
            .position(|pending| pending.wake.loop_id.as_ref() == Some(id));
        let removed = index.and_then(|index| queue.pending.remove(index));
        drop(queue);
        if let Some(pending) = removed {
            pending.settle(Settlement::Cancelled);
        }
    }
}

impl Queue {
    fn matches_run(&self, run: &Arc<()>) -> bool {
        self.run.as_ref().is_some_and(|current| Arc::ptr_eq(current, run))
    }
}

pub struct CallInbox {
    live: LiveWakes,
    owner: Arc<()>,
}

impl CallInbox {
    #[must_use]
    pub fn new(live: LiveWakes) -> Self {
        Self {
            live,
            owner: Arc::new(()),
        }
    }

    #[cfg(any(test, feature = "fake"))]
    pub fn bind(&mut self, open: bool) {
        self.bind_run(open.then(|| self.owner.clone()));
    }

    pub fn bind_run(&mut self, run: Option<Arc<()>>) {
        let mut queue = self.live.queue();
        if self.owns(&queue) == run.is_some() && run.as_ref().is_none_or(|run| queue.matches_run(run)) {
            return;
        }
        queue.owner = run.as_ref().map(|_| self.owner.clone());
        queue.run = run;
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

    #[must_use]
    pub fn pending(&self) -> bool {
        pending(&self.live, &self.owner, |wake| !wake.is_screen_context())
    }

    pub fn ready(&self) -> impl Future<Output = ()> + use<> {
        self.ready_for(|wake| !wake.is_screen_context())
    }

    /// Quiet screen context can reach the open call during its current turn.
    pub fn screen_ready(&self) -> impl Future<Output = ()> + use<> {
        self.ready_for(PendingWake::is_screen_context)
    }

    fn ready_for(&self, eligible: fn(&PendingWake) -> bool) -> impl Future<Output = ()> + use<> {
        let live = self.live.clone();
        let owner = self.owner.clone();
        async move {
            loop {
                let ready = live.ready.notified();
                if pending(&live, &owner, eligible) {
                    return;
                }
                ready.await;
            }
        }
    }

    #[must_use]
    pub fn take(&self) -> Option<PendingWake> {
        self.take_for(|wake| !wake.is_screen_context())
    }

    /// # Errors
    /// `send` failed.
    pub async fn deliver(
        &self,
        send: impl AsyncFnOnce(&Wake) -> Result<(), crate::Error>,
    ) -> Result<WakeReply, crate::Error> {
        use crate::Error;
        let Some(mut pending) = self.take() else {
            return Ok(WakeReply::None);
        };
        let reply = if pending.wake.speak {
            WakeReply::Prompt(pending.capture.take())
        } else {
            WakeReply::None
        };
        let result = send(&pending.wake).await;
        pending.settle(match result {
            Ok(()) => Settlement::Delivered,
            Err(Error::Control) => Settlement::Cancelled,
            Err(_) => Settlement::Failed,
        });
        result.map(|()| reply)
    }

    pub fn take_screen(&self) -> Option<PendingWake> {
        self.take_for(PendingWake::is_screen_context)
    }

    fn take_for(&self, eligible: fn(&PendingWake) -> bool) -> Option<PendingWake> {
        let mut queue = self.live.queue();
        if !self.owns(&queue) {
            return None;
        }
        let index = queue.pending.iter().position(eligible)?;
        queue.pending.remove(index)
    }

    /// Wait for the next pending wake and take it.
    #[cfg(any(test, feature = "fake"))]
    pub async fn recv(&mut self) -> Option<PendingWake> {
        self.ready_for(|_| true).await;
        self.take_for(|_| true)
    }
}

fn pending(live: &LiveWakes, owner: &Arc<()>, eligible: fn(&PendingWake) -> bool) -> bool {
    let queue = live.queue();
    queue.owner.as_ref().is_some_and(|bound| Arc::ptr_eq(bound, owner)) && queue.pending.iter().any(eligible)
}

impl Drop for CallInbox {
    fn drop(&mut self) {
        self.bind_run(None);
    }
}
