//! Test support: drive a future until it can make no more progress at this
//! instant, instead of spending a fixed 1024 polls on every settle.
//!
//! A future only makes progress on a poll after a wake. Some wakes are
//! synchronous (a ready channel, a timer already due); `yield_now` and an
//! exhausted coop budget defer theirs to the scheduler. So after a poll that
//! woke nothing, one yield lets the deferred wakes fire: if none reaches the
//! probe, further polls cannot progress and the future is settled.
use std::{
    future::poll_fn,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
};

/// The fixed count this replaces stays the bound on one settle.
const POLLS: usize = 1024;

/// Records a wake and forwards it to the task that drives the settle.
struct Probe {
    woken: AtomicBool,
    task: Waker,
}

impl Wake for Probe {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.woken.store(true, Ordering::SeqCst);
        self.task.wake_by_ref();
    }
}

/// Polls `future` until it is settled or has had `POLLS` polls; returns its
/// output if it completes.
pub(crate) async fn settle<F: Future>(mut future: Pin<&mut F>) -> Option<F::Output> {
    let task = poll_fn(|cx| Poll::Ready(cx.waker().clone())).await;
    let probe = Arc::new(Probe {
        woken: AtomicBool::new(false),
        task,
    });
    let waker = Waker::from(Arc::clone(&probe));
    for _ in 0..POLLS {
        probe.woken.store(false, Ordering::SeqCst);
        if let Poll::Ready(output) = future.as_mut().poll(&mut Context::from_waker(&waker)) {
            return Some(output);
        }
        if !probe.woken.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
            if !probe.woken.load(Ordering::SeqCst) {
                return None;
            }
        }
    }
    None
}

/// Settles `future` and asserts it is still running.
pub(crate) async fn pending<F: Future>(future: Pin<&mut F>) {
    assert!(settle(future).await.is_none());
}
