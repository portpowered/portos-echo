//! Follow-up capture at the settled reply boundary.
use super::{Duration, EchoLink, Error, Future, Instant, LinkEvents, Notice, Options, Source, VoicePort};
use crate::bridge_wake::LoopCapture;
use echo_link::{LinkEvent, MicFrame, MicrophoneRun};

pub(in crate::bridge_voice) async fn microphone(
    run: &mut Option<impl MicrophoneRun>,
) -> Result<Option<MicFrame>, echo_link::Error> {
    match run {
        Some(run) => super::super::earcon::microphone(run).await,
        None => Ok(None),
    }
}

pub(in crate::bridge_voice) fn forward_frame(
    source: &mut Source,
    run: &mut Option<impl MicrophoneRun>,
    frame: Option<MicFrame>,
    port: &impl VoicePort,
    observe: &mut impl FnMut(Notice) -> Result<(), Error>,
) -> Result<(), Error> {
    if !source.retire_expired_loop_capture(run) && source.capture(frame, port)? {
        observe(Notice::Device(LinkEvent::MicrophoneDropped(1)))?;
    }
    Ok(())
}

pub(in crate::bridge_voice) fn loop_window(source: &Source, options: &Options) -> Option<Duration> {
    (options.listen_timeout.is_none() && source.loop_reply.as_ref().is_some_and(LoopCapture::active))
        .then(crate::bridge_endpoint::remote_start::loop_listen)
        .flatten()
}

pub(in crate::bridge_voice) async fn capture_after_reply<L: EchoLink>(
    client: &L,
    (events, microphone): (&mut L::Events, &mut Option<<L::Events as LinkEvents>::Run>),
    source: &mut Source,
    options: &Options,
    loop_window: Option<Duration>,
    cancelled: impl Future<Output = ()>,
    observe: &mut impl FnMut(Notice) -> Result<(), Error>,
) -> Result<bool, Error> {
    let Some(window) = options.listen_timeout else {
        return skip(source.loop_reply.is_some(), "window", observe);
    };
    let mut owner = source.loop_reply.take().filter(|_| loop_window.is_some());
    let for_loop = owner.is_some();
    if source.controller.dispatch_waiting() {
        return skip(for_loop, "dispatch", observe).map(|_| !for_loop);
    }
    if let Some(owner) = &owner {
        source.retire_expired_loop_capture(microphone);
        if !loop_capture_allowed(source, owner) {
            return skip(true, "inactive", observe);
        }
        if let Some((current, until)) = &mut source.loop_capture
            && current.lifetime.same_channel(&owner.lifetime)
        {
            *until = (Instant::now() + window).min(owner.cap);
            return Ok(false);
        }
        source.retire_loop_capture(microphone);
        if !source.controller.microphone_finished() {
            return skip(true, "microphone", observe);
        }
    } else if !crate::bridge_endpoint::remote_start::take_followup() {
        return Ok(true);
    }
    let deadline =
        (Instant::now() + Duration::from_secs(2)).min(source.controller.run_ceiling().ok_or(Error::Deadline)?);
    let deadline = owner.as_ref().map_or(deadline, |owner| deadline.min(owner.cap));
    let request = super::super::remote_admission::followup(client, events, cancelled, deadline, |event| {
        super::super::device(event, true, source, observe)
    });
    let next = tokio::select! {
        biased;
        () = revoked(owner.as_mut()) => None,
        result = request => result?,
    };
    let Some(run) = next.filter(|_| owner.as_ref().is_none_or(|owner| loop_capture_allowed(source, owner))) else {
        let revoked = owner.as_ref().is_some_and(|owner| !loop_capture_allowed(source, owner));
        return skip(for_loop, if revoked { "inactive" } else { "device" }, observe);
    };
    source.count_capture(microphone.replace(run));
    super::super::earcon::reset_capture();
    source.controller.microphone_started();
    if let Some(owner) = owner {
        let until = (Instant::now() + window).min(owner.cap);
        source.loop_capture = Some((owner, until));
        observe(Notice::LoopMicOpened)?;
    }
    Ok(!for_loop)
}

/// A loop tick's reply settled and left its capture closed: trace why.
fn skip(
    for_loop: bool,
    reason: &'static str,
    observe: &mut impl FnMut(Notice) -> Result<(), Error>,
) -> Result<bool, Error> {
    if for_loop {
        observe(Notice::LoopMicSkipped(reason))?;
    }
    Ok(false)
}

/// Trace a loop tick's capture: opened, or why it stayed closed.
pub(in crate::bridge_voice) fn trace(
    trace: &mut crate::bridge_trace::Trace,
    run: Option<&str>,
    notice: &Notice,
) -> Result<(), crate::Error> {
    match notice {
        Notice::LoopMicSkipped(reason) => trace.record("mic.loop_skipped", run, serde_json::json!({"reason":reason})),
        _ => trace.record("mic.opened", run, serde_json::json!({"by":"loop"})),
    }
}

/// A wake word in a Port OS or timer run, which the device sends as a fresh
/// run (`run-pipeline` without a request id): it opens capture for one loop
/// window when the run's loop is armed and nothing is captured now. Otherwise
/// the run drops it, as before.
pub(in crate::bridge_voice) fn wake_word<R: MicrophoneRun>(
    source: &mut Source,
    microphone: &mut Option<R>,
    run: R,
    observe: &mut impl FnMut(Notice) -> Result<(), Error>,
) -> Result<(), Error> {
    let window = crate::bridge_endpoint::remote_start::loop_listen();
    let owner = source
        .loop_owner
        .clone()
        .filter(|owner| loop_capture_allowed(source, owner));
    let (Some(owner), Some(window), true) = (owner, window, source.controller.microphone_finished()) else {
        return Ok(());
    };
    source.count_capture(microphone.replace(run));
    super::super::earcon::reset_capture();
    source.controller.microphone_started();
    source.loop_capture = Some((owner.clone(), (Instant::now() + window).min(owner.cap)));
    observe(Notice::LoopMicOpened)
}

fn loop_capture_allowed(source: &Source, owner: &LoopCapture) -> bool {
    owner.active() && !source.muted && !source.controller.ending() && !crate::bridge_endpoint::voice::close_requested()
}

async fn revoked(owner: Option<&mut LoopCapture>) {
    if let Some(owner) = owner {
        let _ = owner.lifetime.changed().await;
    } else {
        std::future::pending::<()>().await;
    }
}
