//! The authenticated idle waiter lends its earcon owner to connection events.
use super::{Context, Phase};
use crate::{Error, bridge_trace::Trace, bridge_voice::ServeNotice};
use echo_link::{EchoLink, LinkEvent, LinkEvents};
use serde_json::json;
use std::{
    cell::{Cell, RefCell},
    future::Future,
};

struct Runtime {
    trace: Trace,
    signin: Cell<bool>,
    idle: RefCell<Option<Context>>,
}
tokio::task_local! { static RUNTIME: Runtime; }

pub(crate) async fn runtime<T>(trace: Trace, work: impl Future<Output = T>) -> T {
    RUNTIME
        .scope(
            Runtime {
                trace,
                signin: Cell::default(),
                idle: RefCell::default(),
            },
            work,
        )
        .await
}

pub(crate) fn signin_completed() {
    let _ = RUNTIME.try_with(|r| r.signin.set(true));
}

pub(crate) fn discard_signin() {
    let _ = RUNTIME.try_with(|r| {
        if r.signin.take() {
            skipped("admission_failed");
        }
    });
}

pub(crate) fn paired(trace: Option<&Trace>) {
    if RUNTIME.try_with(request).is_err()
        && let Some(trace) = trace
    {
        let _ = trace
            .clone()
            .record("connect.chime_skipped", None, json!({"reason":"speaker_unavailable"}));
    }
}

fn request(runtime: &Runtime) {
    if let Some(context) = runtime.idle.borrow().as_ref() {
        let mut state = context.state();
        if state.phase == Phase::Idle && !state.closing {
            state.phase = Phase::Active;
            state.connect = true;
            state.stop = false;
            state.receipt = false;
            context.changed.notify_waiters();
            return;
        }
    }
    skipped("speaker_unavailable");
}

pub(super) fn finished(full: bool) {
    if full {
        let _ = RUNTIME.try_with(|r| r.trace.clone().record("connect.chime_played", None, json!({})));
    } else {
        skipped("interrupted");
    }
}

pub(super) fn skipped(reason: &'static str) {
    let _ = RUNTIME.try_with(|r| {
        r.trace
            .clone()
            .record("connect.chime_skipped", None, json!({"reason":reason}))
    });
}

pub(in crate::bridge_voice) async fn idle_scope<T>(
    client: &impl EchoLink,
    work: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    if RUNTIME.try_with(|_| ()).is_err() {
        return work.await;
    }
    super::own(client, Context::default(), async {
        tokio::select! {
            biased;
            () = super::failed() => Err(Error::Wyoming),
            result = work => result,
        }
    })
    .await
}

pub(in crate::bridge_voice) struct Idle;

impl Idle {
    pub(in crate::bridge_voice) fn available(blocked: bool) -> Self {
        let idle = Self;
        idle.update(blocked);
        idle
    }

    pub(in crate::bridge_voice) fn update(&self, blocked: bool) {
        let _ = RUNTIME.try_with(|r| {
            *r.idle.borrow_mut() = super::current().filter(|_| !blocked);
            if blocked {
                super::preempt();
            }
            if r.signin.take() {
                request(r);
            }
        });
    }
}

impl Drop for Idle {
    fn drop(&mut self) {
        let _ = RUNTIME.try_with(|r| r.idle.borrow_mut().take());
    }
}

/// Cut an in-flight jingle and consume its own Played before admitting a wake.
pub(in crate::bridge_voice) async fn settle(
    events: &mut impl LinkEvents,
    muted: &mut bool,
    observe: &mut impl FnMut(ServeNotice) -> Result<(), Error>,
) -> Result<(), Error> {
    if !super::current().is_some_and(|c| c.state().connect) {
        return Ok(());
    }
    super::preempt();
    loop {
        tokio::select! {
            biased;
            result = super::idle() => return result,
            event = events.recv() => {
                let event = event?.ok_or(Error::Wyoming)?;
                if super::receipt(&event) { continue; }
                let event = match event {
                    LinkEvent::Mute(value) => { *muted = value; LinkEvent::Mute(value) }
                    LinkEvent::MicrophoneDropped(n) => LinkEvent::MicrophoneDropped(n),
                    LinkEvent::Other | LinkEvent::Played => continue,
                    LinkEvent::StaleRemoteCapture | LinkEvent::RemoteCapture { .. } => LinkEvent::StaleRemoteCapture,
                    LinkEvent::Wake(_) => return Err(Error::Wyoming),
                };
                observe(ServeNotice::Device(event))?;
            }
        }
    }
}
