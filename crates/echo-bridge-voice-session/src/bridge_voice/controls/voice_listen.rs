//! Keep capture and the run owned while a settled reply waits for activity.
#[path = "voice_listen/capture.rs"]
pub(super) mod capture;
use capture::{capture_after_reply, forward_frame, loop_window, microphone};
#[path = "voice_listen/wake.rs"]
pub(super) mod wake;
use super::{Error, Event, GenerationOutcome, MediaEvent, Notice, Options, Source, VoicePort};
use crate::bridge_speaker::Speaker;
use echo_core_api::{ReplyFrame, SessionOutcome, SessionTurnEvent, SessionWait};
use echo_link::{EchoLink, LinkEvent, LinkEvents, ReplySink};
use std::{future::Future, time::Duration};
use tokio::time::Instant;

pub(super) async fn until(deadline: Option<Instant>) {
    if let Some(deadline) = deadline {
        tokio::time::sleep_until(deadline).await;
    } else {
        std::future::pending::<()>().await;
    }
}

pub(super) fn remote_cut(port: &mut impl VoicePort, source: &mut Source) -> Result<(), Error> {
    source.controller.request_end();
    source.controller.cut();
    port.retire_audio();
    source.reply.discard_output();
    Err(Error::Control)
}

pub(super) async fn forward(
    speaker: &Speaker,
    sink: Option<&impl ReplySink>,
    pending: Option<&ReplyFrame>,
) -> Result<bool, Error> {
    let sink = sink.ok_or(Error::Wyoming)?;
    let frame = pending.ok_or(Error::Audio)?;
    super::earcon::preempt();
    super::earcon::idle().await?;
    speaker.write_reply(sink, frame).await
}

/// Every reply of one run; the run's open speech latch is reported at its end.
pub(super) async fn replies<L: EchoLink>(
    client: &L,
    input: (&mut L::Events, &mut Option<<L::Events as LinkEvents>::Run>),
    port: &mut impl VoicePort,
    (source, drain): (&mut Source, &mut Option<crate::clock_receipt::VoiceDrain>),
    options: &Options,
    cancelled: impl Future<Output = ()>,
    observe: &mut impl FnMut(Notice) -> Result<(), Error>,
) -> Result<(), Error> {
    let result = reply_loop(client, input, port, (&mut *source, drain), options, cancelled, observe).await;
    let marks = super::voice_wait::run_marks::run_ended(source, observe);
    result.and(marks)
}

async fn reply_loop<L: EchoLink>(
    client: &L,
    input: (&mut L::Events, &mut Option<<L::Events as LinkEvents>::Run>),
    port: &mut impl VoicePort,
    context: (&mut Source, &mut Option<crate::clock_receipt::VoiceDrain>),
    options: &Options,
    cancelled: impl Future<Output = ()>,
    observe: &mut impl FnMut(Notice) -> Result<(), Error>,
) -> Result<(), Error> {
    let (events, microphone) = input;
    let (source, drain) = context;
    let mut generation_options = *options;
    let mut previous = super::Stats::default();
    tokio::pin!(cancelled);
    loop {
        let outcome = super::generation(
            client,
            (events, microphone),
            port,
            (source, drain),
            &generation_options,
            cancelled.as_mut(),
            observe,
        )
        .await?;
        if let GenerationOutcome::Cut { receipt_owed } = outcome {
            if !source.controller.cutting() {
                return Err(Error::Control);
            }
            // An applied end cut the reply: it settles and the run closes.
            let followup = options.listen_timeout.is_some()
                || loop_window(source, options).is_some()
                || source.controller.ending();
            source.loop_reply = None;
            if !settle_cut(source, receipt_owed, followup, observe)? {
                generation_options.response_deadline = source.controller.replacement_deadline()?;
                source.controller.set_response_due(generation_options.response_deadline);
                continue;
            }
        }
        if source.controller.follow_up() == echo_core_api::FollowUp::Unanswered {
            break;
        }
        if settles_each(source, port, options) {
            settled(source, port, &mut previous, observe)?;
        }
        if !after_reply(
            client,
            (events, microphone),
            port,
            (source, drain),
            &generation_options,
            cancelled.as_mut(),
            observe,
        )
        .await?
        {
            break;
        }
        generation_options.response_deadline = source.controller.replacement_deadline()?;
        source.controller.set_response_due(generation_options.response_deadline);
    }
    if source.controller.ending() {
        tokio::time::timeout(options.played_timeout, flush_end(port))
            .await
            .map_err(|_| Error::Deadline)??;
    }
    Ok(())
}

async fn flush_end(port: &mut impl VoicePort) -> Result<(), Error> {
    if crate::bridge_endpoint::voice::close_requested() {
        port.end_remote().await
    } else {
        port.flush_session_answer().await
    }
}

fn settle_cut(
    source: &mut Source,
    receipt_owed: bool,
    followup: bool,
    observe: &mut impl FnMut(Notice) -> Result<(), Error>,
) -> Result<bool, Error> {
    source.controller.cut_settled(receipt_owed);
    observe(Notice::ReplyPaused)?;
    if followup {
        // The cut reply settles with no playback left open, even if the
        // model says nothing more.
        source.controller.cut_played();
    }
    Ok(followup)
}

async fn after_reply<L: EchoLink>(
    client: &L,
    (events, microphone): (&mut L::Events, &mut Option<<L::Events as LinkEvents>::Run>),
    port: &mut impl VoicePort,
    (source, drain): (&mut Source, &mut Option<crate::clock_receipt::VoiceDrain>),
    options: &Options,
    cancelled: impl Future<Output = ()>,
    observe: &mut impl FnMut(Notice) -> Result<(), Error>,
) -> Result<bool, Error> {
    tokio::pin!(cancelled);
    source.retire_expired_loop_capture(microphone);
    // A granted end closes at the settled reply boundary.
    if source.controller.ending() {
        return Ok(false);
    }
    let mut effective = *options;
    let loop_window = loop_window(source, options);
    effective.listen_timeout = options.listen_timeout.or(loop_window);
    let followup = capture_after_reply(
        client,
        (events, microphone),
        (&mut *source, &*port, &mut *drain),
        &effective,
        loop_window,
        cancelled.as_mut(),
        observe,
    )
    .await?;
    if crate::bridge_endpoint::voice::close_requested() {
        source.controller.request_end();
        return Ok(false);
    }
    if !followup
        && !source.controller.dispatch_waiting()
        && source.controller.loop_hold().is_none()
        && !port.connect_waiting()
        && !port.wake_pending()
    {
        crate::bridge_wake::park::request(&source.controller);
        return Ok(false);
    }
    source.controller.listen_after_reply(window(source, &effective)?)?;
    think(client, source, observe).await?;
    let listening = listen(
        (events, microphone),
        port,
        (source, drain),
        followup,
        cancelled.as_mut(),
        observe,
    );
    crate::bridge_speaker::Speaker::idle_scope(client, Box::pin(listening)).await
}

/// A delegated turn ended. The hand-off never says why the voice delegated,
/// so the runner's own `end_session` call is the only end authority. Once it
/// is applied and the runner finishes with nothing to hand back, the reply
/// owes no delegated answer: the farewell already spoken is all of it.
/// A delegated turn completed. An answer handed to a voice to speak
/// (`voice_owed`) gets that long from now: the run's response wait counts
/// from the answer, not from the text, so a long turn leaves the voice its
/// time.
pub(super) async fn complete_turn(
    (answered, voice_owed): (bool, Option<Duration>),
    port: &mut impl VoicePort,
    source: &mut Source,
) -> Result<(), Error> {
    if let Some(owed) = voice_owed {
        source.controller.set_response_due(Instant::now() + owed);
    }
    let completion = source.controller.dispatch_completed(answered, false);
    if completion.outcome == Some(Ok(SessionOutcome::FinishReply)) {
        close_reply(port, source).await?;
    }
    Ok(())
}

/// An applied end: stop what it supersedes, and finish a farewell that was
/// only held open for the delegated answer.
pub(super) async fn end_if_ended(port: &mut impl VoicePort, source: &mut Source) -> Result<(), Error> {
    if source.end_if_ended(port)? {
        close_reply(port, source).await?;
    }
    Ok(())
}

/// Finish the reply after the audio that has already arrived.
async fn close_reply(port: &mut impl VoicePort, source: &mut Source) -> Result<(), Error> {
    if !source.reply.finished() {
        while let Some(frame) = port.ready_audio().await? {
            source.audio(&frame)?;
            tokio::task::yield_now().await;
        }
        source.reply.finish()?;
    }
    Ok(())
}

async fn clock_step(drain: &mut Option<crate::clock_receipt::VoiceDrain>) {
    match drain {
        Some(drain) => drain.acknowledge().await,
        None => std::future::pending().await,
    }
}

/// A silent gap in a running turn is Thinking, even with more playout queued.
pub(super) fn playout_notice(reply: &crate::bridge_codex::ReplyAudio, delegating: bool) -> Option<Notice> {
    Some(match (reply.mouth_change()?, delegating) {
        (true, _) => Notice::ReplyStarted,
        (false, true) => Notice::Thinking,
        (false, false) => Notice::ReplyPaused,
    })
}

pub(super) async fn think<L: EchoLink>(
    client: &L,
    source: &mut Source,
    observe: &mut impl FnMut(Notice) -> Result<(), Error>,
) -> Result<(), Error> {
    super::voice_wait::run_marks::report(source, observe)?;
    if let Some(on) = source.thinking_change() {
        if on {
            // The screen holds this state through queued audio. The mouth's
            // playout edge replaces it once the reply reaches the speaker.
            observe(Notice::Thinking)?;
        }
        // The device indication remains best effort.
        let _ = tokio::time::timeout(Duration::from_secs(1), client.thinking(on)).await;
    }
    Ok(())
}

/// A listening run settles each reply. So does a run without a listen
/// window once a loop or a queued wake follows the reply (a loop's ticks, a
/// Port OS inject): each reply has its own `reply.played` row, and the run's
/// end adds none (`settled_replies`).
fn settles_each(source: &Source, port: &impl VoicePort, options: &Options) -> bool {
    options.listen_timeout.is_some()
        || source.settled_replies != 0
        || source.controller.loop_hold().is_some()
        || port.wake_pending()
}

fn settled(
    source: &mut Source,
    port: &impl VoicePort,
    previous: &mut super::Stats,
    observe: &mut impl FnMut(Notice) -> Result<(), Error>,
) -> Result<(), Error> {
    source.settled_replies += 1;
    let mut stats = source.stats.clone();
    stats.reply_dropped += source.reply.dropped_frames();
    let totals = stats.clone();
    stats.reply_received -= previous.reply_received;
    stats.reply_sent -= previous.reply_sent;
    stats.reply_dropped -= previous.reply_dropped;
    stats.reply_ducked -= previous.reply_ducked;
    *stats.quality = source.settle(port.rtp_lost());
    source.controller.reply_settled();
    *previous = totals;
    observe(Notice::ReplySettled(stats))?;
    observe(Notice::ReplyPlayed)?;
    Ok(())
}

pub(super) async fn finish_reply(
    text: String,
    port: &mut impl VoicePort,
    source: &mut Source,
    observe: &mut impl FnMut(Notice) -> Result<(), Error>,
) -> Result<(), Error> {
    if source.stale() {
        return Ok(());
    }
    observe(Notice::Transcript {
        role: "assistant".into(),
        text,
        done: true,
    })?;
    if source.controller.reply_ended().outcome != Some(Ok(SessionOutcome::FinishReply)) {
        return Ok(());
    }
    close_reply(port, source).await
}

async fn listen<E: LinkEvents>(
    input: (&mut E, &mut Option<E::Run>),
    port: &mut impl VoicePort,
    context: (&mut Source, &mut Option<crate::clock_receipt::VoiceDrain>),
    followup: bool,
    cancelled: impl Future<Output = ()>,
    observe: &mut impl FnMut(Notice) -> Result<(), Error>,
) -> Result<bool, Error> {
    let (events, microphone) = input;
    let (source, drain) = context;
    tokio::pin!(cancelled);
    let mut turn_started = false;
    let mut held = false;
    let mut loop_hold_changed = source.controller.loop_hold_changed();
    loop {
        source.retire_expired_loop_capture(microphone);
        super::voice_wait::run_marks::report(source, observe)?;
        // A connection's sign-in waits for the phone: only the session's
        // ceiling ends the wait, and the idle window starts again after it.
        let holding = port.connect_waiting();
        if std::mem::replace(&mut held, holding) && !holding {
            source.renew_idle();
        }
        // A granted extension moves the deadline; a requested end closes now.
        let idle = source.controller.idle_deadline().ok_or(Error::Input)?;
        let delegated = source.controller.dispatch_waiting();
        let loop_hold = source.controller.loop_hold();
        let (deadline, expiry) = listen_deadline(source, idle, holding, loop_hold);
        let wake_boundary = wake::at_boundary(source);
        let listening =
            followup || delegated || holding || loop_hold.is_some() || (wake_boundary && port.wake_pending());
        if source.controller.ending() || !listening {
            return Ok(false);
        }
        let wake_ready = port.wake_ready();
        let looping = loop_hold.is_some() || port.wake_pending();
        let wake = tokio::select! {
            biased;
            () = cancelled.as_mut() => return Err(Error::Control),
            () = crate::bridge_endpoint::voice::ending() => {
                source.controller.request_end();
                port.retire_audio();
                return Ok(false);
            }
            // Playback has settled before entering listen. A running delegated
            // turn still owns this reply; finish it before admitting cleanup.
            () = crate::bridge_settings::settings_restart::requested(), if !source.controller.dispatch_in_flight() => return Ok(false),
            () = until(deadline) => {
                if let Some(expiry) = super::voice_wait::listen_lapsed(source, deadline, expiry, looping) { return expiry; }
                false
            },
            result = listening_step((events, microphone), port, source, &mut turn_started, observe) => {
                if result? { return Ok(true); }
                false
            },
            () = wake_ready, if wake_boundary => true,
            _ = loop_hold_changed.changed() => false,
            // Keep the same clock owner across replies. Acknowledge only after
            // due idle expiry, cancellation and ready capture/control work.
            () = clock_step(drain) => false,
        };
        if wake && wake::deliver(port, source, cancelled.as_mut()).await? {
            return Ok(true);
        }
        tokio::task::yield_now().await;
    }
}

fn listen_deadline(
    source: &Source,
    idle: Instant,
    holding: bool,
    loop_hold: Option<Instant>,
) -> (Option<Instant>, SessionWait) {
    let (deadline, expiry) = super::voice_wait::listening(source, idle);
    if holding && expiry == SessionWait::Listen {
        (source.controller.run_ceiling(), SessionWait::Ceiling)
    } else {
        // The timer owner retires the loop and clears its hold at this deadline.
        (
            deadline.filter(|due| expiry != SessionWait::Listen || Some(*due) != loop_hold),
            expiry,
        )
    }
}

async fn listening_step<E: LinkEvents>(
    (events, microphone): (&mut E, &mut Option<E::Run>),
    port: &mut impl VoicePort,
    source: &mut Source,
    turn_started: &mut bool,
    observe: &mut impl FnMut(Notice) -> Result<(), Error>,
) -> Result<bool, Error> {
    tokio::select! {
        event = events.recv() => match event?.ok_or(Error::Wyoming)? {
            LinkEvent::Wake(run) if crate::bridge_endpoint::remote_start::remote() => {
                capture::wake_word(source, microphone, run, observe)?;
            }
            event => super::device(&event, true, source, observe)?,
        },
        // A device that already ended capture keeps the run until idle or
        // explicit end; its settled EOF is never polled again.
        frame = self::microphone(microphone), if !source.controller.microphone_finished() => {
            forward_frame(source, microphone, frame?, port, observe)?;
        },
        () = until(source.silence_due()) => source.send_silence(microphone, port)?,
        event = port.next() => {
            let event = event?;
            // The runner can start before the native hand-off identifies the
            // request. Keep Played until the hand-off or speech opens a reply.
            if !source.stale() && matches!(event.control_event(), Some(Event::TurnStarted { .. })) {
                source.controller.turn(|session| SessionTurnEvent::DispatchWhileListening { session });
                *turn_started = true;
                super::media(event, port, source, observe).await?;
                return Ok(false);
            }
            if activity(&event) {
                // After a barge-in only the model's answer opens a reply.
                // More of the user's speech keeps the run listening for it.
                if source.stale() && !answer(&event) {
                    source.renew_idle();
                    super::media(event, port, source, observe).await?;
                    return Ok(false);
                }
                // An already-started follow-up still owes its acknowledgement
                // and delegated answer in this reply.
                source.resume_reply(*turn_started && source.controller.dispatch_in_flight())?;
                super::media(event, port, source, observe).await?;
                return Ok(true);
            }
            match event.into_parts().0 {
                Some(Event::Session(request)) => {
                    super::session_tools::answer(request, &source.controller, observe)?;
                    end_if_ended(port, source).await?;
                }
                Some(Event::Closed | Event::Tool { .. }) => return Err(Error::Unavailable),
                Some(Event::TurnCompleted { .. }) => source.dispatch_completed(),
                Some(Event::SpeechStopped) => source.user_quiet(),
                // Continuous RTP and stale done frames cannot renew listening.
                Some(_) | None => (),
            }
        },
    }
    Ok(false)
}

fn activity(event: &MediaEvent) -> bool {
    matches!(
        event.control_event(),
        Some(Event::SpeechStarted | Event::ReplyHandoff(_) | Event::TurnStarted { .. })
    ) || matches!(event.control_event(), Some(Event::Transcript { role, done, .. })
            if role == "user" || (role == "assistant" && !done))
}

/// The listen window. Off suppresses new follow-up admission, not work
/// already admitted.
fn window(source: &Source, options: &Options) -> Result<std::time::Duration, Error> {
    if let Some(timeout) = options.listen_timeout {
        return Ok(timeout);
    }
    let deadline = source.controller.replacement_deadline()?;
    Ok(deadline.saturating_duration_since(tokio::time::Instant::now()))
}

/// Activity that is the model's own: a delegated turn or assistant speech.
fn answer(event: &MediaEvent) -> bool {
    matches!(
        event.control_event(),
        Some(Event::ReplyHandoff(_) | Event::TurnStarted { .. })
    ) || matches!(event.control_event(), Some(Event::Transcript { role, .. }) if role == "assistant")
}

#[cfg(test)]
#[path = "tests/voice_listen_tests.rs"]
mod tests;
