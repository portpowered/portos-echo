//! Remote admission uses the same idle device reader as local wake admission.
use super::{ServeNotice, earcon::BufferedCapture, retained_link, voice_kill::Gate};
use crate::{
    Error,
    bridge_endpoint::{
        refusal,
        remote_start::{Run, Start},
        voice::{Voice, unavailable},
    },
};
use echo_contracts::endpoint::{AssistantState, Reply};
use echo_link::{EchoLink, LinkEvent, LinkEvents, MicrophoneRun};
use futures_util::{FutureExt as _, future::FusedFuture};
use std::{cell::Cell, future::Future, pin::Pin, sync::Arc, time::Duration};
use tokio::sync::{oneshot, watch};
use tokio::task::coop::unconstrained;
use tokio::time::{Instant, sleep_until};

#[cfg(test)]
#[path = "tests/remote_capture_cases.rs"]
mod remote_capture_cases;

type DeviceRun<L> = <<L as EchoLink>::Events as LinkEvents>::Run;

pub(super) struct Options<R> {
    silent: fn() -> R,
    buffered: fn(R, BufferedCapture) -> R,
    remote_mic: bool,
}

impl<R> Options<retained_link::Capture<R>> {
    pub(super) fn retained(remote_mic: bool) -> Self {
        Self {
            silent: || retained_link::Capture::Silent,
            buffered: retained_link::Capture::buffered,
            remote_mic,
        }
    }
}

pub(super) struct Admission<R> {
    pub(super) microphone: R,
    pub(super) remote: Option<Run>,
    pub(super) followup: bool,
}

impl<R> Admission<R> {
    pub(super) fn wake(microphone: R) -> Self {
        Self {
            microphone,
            remote: None,
            followup: true,
        }
    }
}

pub(super) async fn next(endpoint: Option<&Voice>, enabled: bool) -> Start {
    if let Some(endpoint) = endpoint.filter(|_| enabled) {
        endpoint.next_start().await
    } else {
        std::future::pending().await
    }
}

pub(super) async fn stop(
    cancelled: impl Future<Output = ()>,
    lease: Option<watch::Receiver<()>>,
    stopped: &Cell<bool>,
) {
    if let Some(mut lease) = lease {
        tokio::select! {
            () = cancelled => {}
            _ = lease.changed() => stopped.set(true),
        }
    } else {
        cancelled.await;
    }
}

/// Keep Cron alive to commit the decision. On shutdown, return false and
/// leave the in-flight claim on disk for recovery.
pub(super) async fn wait_for_timer_settlement(
    settlement: Option<oneshot::Receiver<()>>,
    cancelled: Pin<&mut impl FusedFuture<Output = ()>>,
) -> bool {
    let Some(settled) = settlement else {
        return true;
    };
    if cancelled.is_terminated() {
        return false;
    }
    tokio::select! {
        biased;
        () = cancelled => false,
        _ = settled => true,
    }
}

pub(super) async fn settle(client: &impl EchoLink, endpoint: Option<&Voice>, stopped: bool) -> Result<(), Error> {
    let endpoint = endpoint.ok_or(Error::Control)?;
    if stopped {
        client.end_run().await?;
        endpoint.remote_failed();
    } else if endpoint.close_requested() {
        super::earcon::preempt();
        super::earcon::idle().await?;
        client.end_run().await?;
        endpoint.close_finished();
    } else {
        return Err(Error::Control);
    }
    Ok(())
}

pub(super) async fn prepare<L: EchoLink>(
    link: (&L, &mut L::Events),
    (endpoint, start): (&Voice, Start),
    options: &Options<DeviceRun<L>>,
    policy: (&mut bool, &mut Gate<'_>),
    observe: &mut impl FnMut(ServeNotice) -> Result<(), Error>,
) -> Result<Option<Admission<DeviceRun<L>>>, Error> {
    if start.cancelled() {
        return Ok(None);
    }
    policy.1.sync(observe)?;
    if start.payload.initial_text.is_some() {
        let id = match endpoint.begin_start(start.text_state(), start.owner.as_ref()) {
            Ok(id) => id,
            Err(outcome) => {
                start.refuse(outcome);
                return Ok(None);
            }
        };
        let followup = start.payload.listen && options.remote_mic;
        return Ok(Some(Admission {
            microphone: (options.silent)(),
            remote: Some(start.admit(&id, options.remote_mic)),
            followup,
        }));
    }
    prepare_capture(link, (endpoint, start), options, policy, observe).await
}

async fn prepare_capture<L: EchoLink>(
    link: (&L, &mut L::Events),
    (endpoint, start): (&Voice, Start),
    options: &Options<DeviceRun<L>>,
    policy: (&mut bool, &mut Gate<'_>),
    observe: &mut impl FnMut(ServeNotice) -> Result<(), Error>,
) -> Result<Option<Admission<DeviceRun<L>>>, Error> {
    if !options.remote_mic {
        // The configured Wyoming peer has no correlated capture: not a transient state.
        start.refuse(refusal("NOT_SUPPORTED"));
        return Ok(None);
    }
    let id = match endpoint.begin_start(AssistantState::Listening, start.owner.as_ref()) {
        Ok(id) => id,
        Err(outcome) => {
            start.refuse(outcome);
            return Ok(None);
        }
    };
    let stopped = match capture(
        (link.0, &mut *link.1),
        &start,
        policy,
        crate::bridge_endpoint::voice::ending(),
        observe,
    )
    .await
    {
        Ok(Capture::Matched((microphone, frames))) if !start.cancelled() => {
            let followup = start.payload.listen;
            endpoint.remote_admitted(&id);
            return Ok(Some(Admission {
                microphone: (options.buffered)(microphone, frames),
                remote: Some(start.admit(&id, false)),
                followup,
            }));
        }
        stopped => stopped,
    };
    if endpoint.park_opening() {
        endpoint.reopen_failed();
        if endpoint.close_requested() {
            endpoint.close_finished();
        }
    } else {
        endpoint.remote_failed();
    }
    match stopped? {
        Capture::Wake(microphone, outcome) => {
            start.refuse(outcome);
            Ok(Some(Admission::wake(microphone)))
        }
        Capture::Refused(outcome) => {
            start.refuse(outcome);
            Ok(None)
        }
        Capture::Matched(_) => {
            link.0.end_run().await?;
            Ok(None)
        }
    }
}

enum Capture<R> {
    Wake(R, Reply),
    Matched((R, BufferedCapture)),
    Refused(Reply),
}

enum OpenCapture<R> {
    Wake(R),
    Remote((R, BufferedCapture)),
}

enum CaptureStop {
    Deadline,
    Refused(Reply),
    Blocked(Reply),
}

async fn buffer<R: MicrophoneRun>(open: &mut Option<OpenCapture<R>>) -> Result<(), Error> {
    if let Some(OpenCapture::Remote((run, frames))) = open
        && !frames.ended()
    {
        frames.push(run.recv().await?)
    } else {
        std::future::pending().await
    }
}

async fn capture<L: EchoLink>(
    (client, events): (&L, &mut L::Events),
    start: &Start,
    (muted, gate): (&mut bool, &mut Gate<'_>),
    ending: impl Future<Output = ()>,
    observe: &mut impl FnMut(ServeNotice) -> Result<(), Error>,
) -> Result<Capture<DeviceRun<L>>, Error> {
    let mut open = None;
    let outcome = capture_outcome((client, events), start, (muted, gate), ending, observe, &mut open).await;
    if open.is_some() {
        client.end_run().await?;
    }
    outcome
}

async fn capture_outcome<L: EchoLink>(
    (client, events): (&L, &mut L::Events),
    start: &Start,
    (muted, gate): (&mut bool, &mut Gate<'_>),
    ending: impl Future<Output = ()>,
    observe: &mut impl FnMut(ServeNotice) -> Result<(), Error>,
    open: &mut Option<OpenCapture<DeviceRun<L>>>,
) -> Result<Capture<DeviceRun<L>>, Error> {
    let request = echo_mcp_auth::new_request_id().map_err(|_| Error::Unavailable)?;
    let reservation = Arc::<str>::from(request.as_str());
    let stop = wait_for_capture_stop(
        (client, events),
        start,
        (muted, gate),
        ending,
        observe,
        open,
        &reservation,
    )
    .await;
    // Close the reservation to new responses while retaining the ID for events already queued.
    drop(reservation);
    let deadline_reached = matches!(stop, Ok(CaptureStop::Deadline));
    let drained = drain_capture(events, &request, open, muted, observe, deadline_reached);
    let stop = stop?;
    let muted = drained? || *muted;
    // The wait timer can still be pending when the deadline branch wins.
    let killed = (deadline_reached || matches!(open, Some(OpenCapture::Wake(_)))) && gate.sync(observe)?;
    Ok(resolve_capture(stop, open, muted, killed))
}

async fn wait_for_capture_stop<L: EchoLink>(
    (client, events): (&L, &mut L::Events),
    start: &Start,
    (muted, gate): (&mut bool, &mut Gate<'_>),
    ending: impl Future<Output = ()>,
    observe: &mut impl FnMut(ServeNotice) -> Result<(), Error>,
    open: &mut Option<OpenCapture<DeviceRun<L>>>,
    reservation: &Arc<str>,
) -> Result<CaptureStop, Error> {
    let deadline = start.received + Duration::from_secs(2);
    let send = client.request_remote_capture(Arc::downgrade(reservation), deadline.into_std());
    let mut lease = start.lease();
    tokio::pin!(send, ending);
    let mut issued = false;
    loop {
        tokio::select! {
            biased;
            _ = lease.changed() => break Ok(CaptureStop::Refused(unavailable())),
            () = gate.wait() => break gate.sync(observe).map(|_| CaptureStop::Blocked(refusal("DISABLED"))),
            () = &mut ending => break Ok(CaptureStop::Refused(no_capture())),
            () = sleep_until(deadline) => break Ok(CaptureStop::Deadline),
            result = &mut send, if !issued => {
                if result.is_err() {
                    break Ok(CaptureStop::Refused(no_capture()));
                }
                issued = true;
            }
            event = events.recv() => {
                let event = event?.ok_or(Error::Wyoming)?;
                if capture_event(event, reservation, open, muted, observe)? {
                    break Ok(CaptureStop::Blocked(refusal("MUTED")));
                }
                if matches!(open, Some(OpenCapture::Wake(_))) {
                    break Ok(CaptureStop::Refused(no_capture()));
                }
            }
            result = buffer(open) => result?,
        }
    }
}

fn drain_capture<E: LinkEvents>(
    events: &mut E,
    request: &str,
    open: &mut Option<OpenCapture<E::Run>>,
    muted: &mut bool,
    observe: &mut impl FnMut(ServeNotice) -> Result<(), Error>,
    drain_pcm: bool,
) -> Result<bool, Error> {
    let mut result = Ok(false);
    loop {
        // A cooperative yield is not an empty queue. Poll the cancellation-safe
        // receive once without charging its budget or waiting for another event.
        let Some(event) = unconstrained(events.recv()).now_or_never() else {
            // The adapter may hold a mute event until the run yields its queued PCM and EOF.
            if drain_pcm && let Some(buffered) = unconstrained(buffer(open)).now_or_never() {
                match buffered {
                    Ok(()) => continue,
                    Err(error) => return result.and(Err(error)),
                }
            }
            return result;
        };
        match event.map_err(Error::from).and_then(|event| event.ok_or(Error::Wyoming)) {
            Ok(event) => {
                let observed = capture_event(event, request, open, muted, observe);
                result = result.and_then(|seen_mute| observed.map(|blocked| seen_mute || blocked));
            }
            Err(error) => return result.and(Err(error)),
        }
    }
}

fn resolve_capture<R>(stop: CaptureStop, open: &mut Option<OpenCapture<R>>, muted: bool, killed: bool) -> Capture<R> {
    let allow_remote = matches!(stop, CaptureStop::Deadline);
    let reply = match stop {
        CaptureStop::Blocked(outcome) => return Capture::Refused(outcome),
        CaptureStop::Refused(outcome) => outcome,
        CaptureStop::Deadline if killed => return Capture::Refused(refusal("DISABLED")),
        CaptureStop::Deadline if muted => return Capture::Refused(refusal("MUTED")),
        CaptureStop::Deadline => no_capture(),
    };
    match open.take() {
        Some(OpenCapture::Remote(run)) if allow_remote => Capture::Matched(run),
        Some(OpenCapture::Wake(run)) if !muted && !killed => Capture::Wake(run, reply),
        remaining => {
            *open = remaining;
            Capture::Refused(reply)
        }
    }
}

fn capture_event<R>(
    event: LinkEvent<R>,
    request: &str,
    open: &mut Option<OpenCapture<R>>,
    muted: &mut bool,
    observe: &mut impl FnMut(ServeNotice) -> Result<(), Error>,
) -> Result<bool, Error> {
    match event {
        LinkEvent::RemoteCapture { request_id, run } if request_id == request => {
            *open = Some(OpenCapture::Remote((run, BufferedCapture::default())));
        }
        // A new wake replaces the adapter's current run, including a queued remote run.
        LinkEvent::Wake(run) => *open = Some(OpenCapture::Wake(run)),
        LinkEvent::Mute(value) => {
            *muted = value;
            observe(ServeNotice::Device(LinkEvent::Mute(value)))?;
            return Ok(value);
        }
        LinkEvent::RemoteCapture { .. } | LinkEvent::StaleRemoteCapture => {
            observe(ServeNotice::Device(LinkEvent::StaleRemoteCapture))?;
        }
        LinkEvent::MicrophoneDropped(count) => observe(ServeNotice::Device(LinkEvent::MicrophoneDropped(count)))?,
        LinkEvent::Played | LinkEvent::Other => {}
    }
    Ok(false)
}

fn no_capture() -> Reply {
    refusal("NOT_READY")
}

// Text admission and its first reply never wait on capture. Offer one
// negotiated device run at the point where follow-up becomes eligible.
pub(super) async fn followup<L: EchoLink>(
    client: &L,
    events: &mut L::Events,
    cancelled: impl Future<Output = ()>,
    deadline: Instant,
    mut observe: impl FnMut(&LinkEvent<DeviceRun<L>>) -> Result<(), Error>,
) -> Result<Option<DeviceRun<L>>, Error> {
    let request: Arc<str> = echo_mcp_auth::new_request_id().map_err(|_| Error::Unavailable)?.into();
    let work = async {
        if client
            .request_remote_capture(Arc::downgrade(&request), deadline.into_std())
            .await
            .is_err()
        {
            return Ok(None);
        }
        loop {
            let event = events.recv().await?.ok_or(Error::Wyoming)?;
            match event {
                LinkEvent::RemoteCapture { request_id, run } if request_id == request.as_ref() => return Ok(Some(run)),
                LinkEvent::Mute(true) => {
                    observe(&event)?;
                    return Ok(None);
                }
                _ => observe(&event)?,
            }
        }
    };
    tokio::select! {
        biased;
        () = cancelled => Err(Error::Control),
        () = crate::bridge_endpoint::voice::ending() => Ok(None),
        () = sleep_until(deadline) => Ok(None),
        result = work => result,
    }
}
