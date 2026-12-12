//! The authenticated idle waiter lends its earcon owner to connection events.
use super::{Context, Sound};
use crate::{
    Error,
    bridge_endpoint::{PairedListener, paired_scope},
    bridge_settings::{signin_scope, take_signin},
    bridge_trace::Trace,
    bridge_voice::ServeNotice,
};
use echo_link::{EchoLink, LinkEvent, LinkEvents};
use serde_json::json;
use std::{cell::RefCell, future::Future};

struct Runtime {
    trace: Trace,
    idle: RefCell<Option<Context>>,
}
tokio::task_local! { static RUNTIME: Runtime; }

/// The Settings sign-ins completed inside `work` (`echo_bridge_host::bridge_settings::signin_scope`)
/// and the endpoint's first pairings (`bridge_endpoint::paired_scope`) are the ones this runtime's
/// connect earcon takes.
pub async fn runtime<T>(trace: Trace, work: impl Future<Output = T>) -> T {
    RUNTIME
        .scope(
            Runtime {
                trace,
                idle: RefCell::default(),
            },
            paired_scope(&Chime, signin_scope(work)),
        )
        .await
}

/// The connect earcon as the endpoint's pairing listener.
struct Chime;

impl PairedListener for Chime {
    fn paired(&self, trace: Option<&Trace>) {
        paired(trace);
    }
}

pub fn discard_signin() {
    let _ = RUNTIME.try_with(|_| {
        if take_signin() {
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
    if runtime.idle.borrow().as_ref().is_none_or(|c| c.start().is_err()) {
        skipped("speaker_unavailable");
    }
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

/// # Errors
/// `work` failed, or the connect earcon failed.
pub async fn idle_scope<T>(client: &impl EchoLink, work: impl Future<Output = Result<T, Error>>) -> Result<T, Error> {
    if RUNTIME.try_with(|_| ()).is_err() {
        return work.await;
    }
    super::own(client, Sound::Connect, async {
        tokio::select! {
            biased;
            () = super::failed() => Err(Error::Wyoming),
            result = work => result,
        }
    })
    .await
}

pub struct Idle(Option<Context>);

impl Idle {
    #[must_use]
    pub fn available(blocked: bool) -> Self {
        let idle = Self(super::current());
        idle.update(blocked);
        idle
    }

    pub fn update(&self, blocked: bool) {
        let _ = RUNTIME.try_with(|r| {
            r.idle.borrow_mut().clone_from(if blocked { &None } else { &self.0 });
            if blocked {
                super::preempt();
            }
            if take_signin() {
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
///
/// # Errors
/// The device failed or muted, or `observe` failed.
pub async fn settle(
    events: &mut impl LinkEvents,
    muted: &mut bool,
    observe: &mut impl FnMut(ServeNotice) -> Result<(), Error>,
) -> Result<(), Error> {
    if !super::current().is_some_and(|c| c.sound == Sound::Connect && c.state().phase == super::Phase::Active) {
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
                    LinkEvent::Dropped(dropped) => LinkEvent::Dropped(dropped),
                    LinkEvent::Other | LinkEvent::Played => continue,
                    LinkEvent::StaleRemoteCapture | LinkEvent::RemoteCapture { .. } => LinkEvent::StaleRemoteCapture,
                    LinkEvent::Wake(_) => return Err(Error::Wyoming),
                };
                observe(ServeNotice::Device(event))?;
            }
        }
    }
}

#[cfg(test)]
pub(super) async fn connect_receipt(events: &mut impl LinkEvents, pairing: bool) -> Result<(), Error> {
    let _idle = Idle::available(false);
    if pairing {
        paired(None);
    }
    assert!(super::active());
    loop {
        tokio::select! {
            result = super::idle() => return result,
            event = events.recv() => assert!(super::receipt(&event.unwrap().unwrap())),
        }
    }
}
