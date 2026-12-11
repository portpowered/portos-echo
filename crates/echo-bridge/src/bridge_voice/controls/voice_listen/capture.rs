//! Follow-up capture at the settled reply boundary.
use super::{Duration, EchoLink, Error, Future, Instant, LinkEvents, Notice, Options, Source};
use echo_link::MicrophoneRun;

pub(in crate::bridge_voice) fn loop_window(source: &Source, options: &Options) -> Option<Duration> {
    options
        .listen_timeout
        .is_none()
        .then(|| loop_window_for(source))
        .flatten()
}

fn loop_window_for(source: &Source) -> Option<Duration> {
    (source.loop_reply && source.controller.loop_hold().is_some_and(|hold| hold > Instant::now()))
        .then(crate::bridge_endpoint::remote_start::loop_listen)
        .flatten()
}

pub(in crate::bridge_voice) async fn capture_after_reply<L: EchoLink>(
    client: &L,
    (events, microphone): (&mut L::Events, &mut <L::Events as LinkEvents>::Run),
    source: &mut Source,
    options: &Options,
    loop_window: Option<Duration>,
    cancelled: impl Future<Output = ()>,
    observe: &mut impl FnMut(Notice) -> Result<(), Error>,
) -> Result<bool, Error> {
    let Some(window) = options.listen_timeout else {
        return Ok(false);
    };
    let for_loop = loop_window.is_some();
    if source.controller.dispatch_waiting() {
        return Ok(!for_loop);
    }
    if for_loop {
        source.retire_expired_loop_capture();
        if source.loop_capture_until.is_some() {
            source.loop_capture_until = Instant::now().checked_add(window);
            return Ok(false);
        }
        if source.muted || !source.controller.microphone_finished() {
            return Ok(false);
        }
    } else if !crate::bridge_endpoint::remote_start::take_followup() {
        return Ok(true);
    }
    let mut hold_changed = source.controller.loop_hold_changed();
    if for_loop && loop_window_for(source).is_none() {
        return Ok(false);
    }
    let deadline =
        (Instant::now() + Duration::from_secs(2)).min(source.controller.run_ceiling().ok_or(Error::Deadline)?);
    let request = super::super::remote_admission::followup(client, events, cancelled, deadline, |event| {
        super::super::device(event, true, source, observe)
    });
    let next = tokio::select! {
        biased;
        _ = hold_changed.changed(), if for_loop => None,
        result = request => result?,
    };
    let Some(run) = next.filter(|_| !for_loop || loop_window_for(source).is_some()) else {
        return Ok(false);
    };
    let stats = std::mem::replace(microphone, run).stats();
    source.stats.received_chunks += stats.received;
    source.stats.dropped_chunks += stats.dropped;
    super::super::earcon::reset_capture();
    source.controller.microphone_started();
    if for_loop {
        source.loop_capture_until = Instant::now().checked_add(window);
        observe(Notice::LoopMicOpened)?;
    }
    Ok(!for_loop)
}
