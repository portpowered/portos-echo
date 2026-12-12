//! Run lifecycle I/O at the playback and capture acknowledgement fences.
use super::{Error, Notice, Options, Source, Stats, VoicePort, voice_listen, voice_session::SessionOptions};
pub(super) use crate::bridge_world::SessionPort as Controller;
use echo_link::{EchoLink, LinkEvent, LinkEvents};
use std::future::Future;
use tokio::time::Instant;

/// What serving one authenticated generation needs: its kill marker, its calls' options and tools,
/// each conversation's session settings and the connect deadline.
#[derive(Clone)]
pub struct ServeOptions<'a> {
    pub kill_path: Option<&'a std::path::Path>,
    pub call: crate::bridge_codex::Options<'a>,
    pub tools: Vec<echo_codex::DynamicTool>,
    pub session: SessionOptions,
    pub connect_timeout: std::time::Duration,
}

/// # Errors
/// As [`super::run`].
pub async fn run_opened<L: EchoLink>(
    client: &L,
    events: &mut L::Events,
    microphone: <L::Events as LinkEvents>::Run,
    port: &mut impl VoicePort,
    (options, opened, admitted): (Options, Instant, Option<Controller>),
    cancelled: impl Future<Output = ()>,
    mut observe: impl FnMut(Notice) -> Result<(), Error>,
) -> Result<Stats, Error> {
    let (mut source, mut microphone) = (run_source(&options, opened, admitted)?, Some(microphone));
    let controller = &source.controller;
    controller.configure_tools(options.listen_timeout, options.session_max)?;
    port.bind_session(Some(controller.token().clone()));
    port.start_muse_run(controller.run_ceiling().ok_or(Error::Deadline)?)?;
    controller.admit_response(options.response_deadline)?;
    // A cut replaces playback, while the run still owns pending clock receipts.
    let mut drain = crate::clock_receipt::Context::current()
        .map(|clock| clock.voice())
        .transpose()?;
    tokio::pin!(cancelled);
    // Retain the reply-loop state once per run rather than embedding it in
    // every conversation/admission future above this boundary.
    let result = Box::pin(voice_listen::replies(
        client,
        (events, &mut microphone),
        port,
        (&mut source, &mut drain),
        &options,
        cancelled.as_mut(),
        &mut observe,
    ))
    .await;
    source.retire_loop_capture(&mut microphone);
    let cleanup = port.finish_muse_run().await;
    if source.controller.parking() {
        port.retire_audio();
        crate::bridge_vision::run(false);
    }
    port.bind_session(None);
    result.and(cleanup)?;
    close(
        client,
        (events, &mut microphone),
        port,
        &mut source,
        options.played_timeout,
        cancelled.as_mut(),
        &mut observe,
    )
    .await?;
    if let Some(drain) = drain.take() {
        drain.finish();
    }
    if options.listen_timeout.is_none() && source.settled_replies == 0 {
        observe(Notice::ReplyPlayed)?;
    }
    source.count_capture(microphone);
    source.stats.reply_dropped += source.reply.dropped_frames();
    *source.stats.quality = source.settle(port.rtp_lost());
    Ok(source.stats)
}

fn run_source(options: &Options, opened: Instant, admitted: Option<Controller>) -> Result<Source, Error> {
    if options.played_timeout.is_zero()
        || Instant::now() >= options.response_deadline
        || options
            .listen_timeout
            .is_some_and(|value| value.is_zero() || Instant::now().checked_add(value).is_none())
        || opened.checked_add(options.session_max).is_none()
    {
        return Err(Error::Deadline);
    }
    let controller = match admitted {
        Some(controller) => controller,
        None => Controller::on_connected_call(
            opened,
            options.listen_timeout,
            options.session_max,
            options.response_deadline,
        )?,
    };
    Source::with_controller(
        options.reply_lead_ms,
        options.muted,
        controller,
        options.standalone_world,
    )
}

/// One run's options from its session's, with the run's response deadline.
pub(super) fn run_options(options: &SessionOptions, response_deadline: Instant) -> Options {
    Options {
        listen_timeout: options.listen_timeout,
        session_max: options.session_max,
        response_deadline,
        played_timeout: options.played_timeout,
        standalone_world: options.standalone_world,
        reply_lead_ms: options.reply_lead_ms,
        muted: options.muted,
    }
}

/// # Errors
/// A timeout is zero or the listen window exceeds the session.
pub fn validate(options: &SessionOptions) -> Result<(), Error> {
    if options.response_timeout.is_zero()
        || options.played_timeout.is_zero()
        || options
            .listen_timeout
            .is_some_and(|value| value.is_zero() || Instant::now().checked_add(value).is_none())
        || options.session_max.is_zero()
        || Instant::now().checked_add(options.session_max).is_none()
    {
        return Err(Error::Input);
    }
    Instant::now()
        .checked_add(options.response_timeout)
        .and_then(|deadline| deadline.checked_add(options.played_timeout))
        .ok_or(Error::Input)?;
    Ok(())
}

/// Execute controller-selected close after both playback acknowledgments.
/// Keep observing mute and draining accepted capture until explicit-end EOF.
pub(super) async fn close<L: echo_link::EchoLink>(
    client: &L,
    input: (&mut L::Events, &mut Option<<L::Events as LinkEvents>::Run>),
    port: &impl super::VoicePort,
    source: &mut super::Source,
    ceiling: std::time::Duration,
    cancelled: impl std::future::Future<Output = ()>,
    observe: &mut impl FnMut(super::Notice) -> Result<(), Error>,
) -> Result<(), Error> {
    let (events, microphone) = input;
    let work = async {
        source.controller.begin_close(source.reply.mouth_due().is_none())?;
        client.end_run().await?;
        while !source.controller.microphone_finished() {
            tokio::select! {
                event = events.recv() => match event? {
                    Some(event) => super::device(&event, true, source, observe)?,
                    None => return Err(Error::Wyoming),
                },
                frame = voice_listen::capture::microphone(microphone) => {
                    if source.capture(frame?, port)? {
                        observe(super::Notice::Device(LinkEvent::MicrophoneDropped(1)))?;
                    }
                },
            }
        }
        source.controller.finish_close(source.reply.mouth_due().is_none())?;
        if source.controller.complete(true, source.reply.mouth_due().is_none()) {
            Ok(())
        } else {
            Err(Error::Wyoming)
        }
    };
    tokio::select! {
        biased;
        () = cancelled => Err(Error::Control),
        result = tokio::time::timeout(ceiling, work) => result.map_err(|_| Error::Deadline)?,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{MediaEvent, Source, VoicePort};
    use super::*;
    use echo_link::{
        EchoLink, LinkConnector, LinkEvent, LinkEvents,
        fake::{Command, FakeConnector, Observer},
    };
    use tokio::time::{Duration, Instant};

    struct Port;
    impl VoicePort for Port {
        fn send(&self, _: echo_media::PcmFrame) -> Result<(), Error> {
            Ok(())
        }
        async fn next(&mut self) -> Result<MediaEvent, Error> {
            std::future::pending().await
        }
        async fn ready_audio(&mut self) -> Result<Option<echo_media::PcmFrame>, Error> {
            std::future::pending().await
        }
    }

    #[test]
    fn session_controller_closing_rejects_activity_and_requires_successful_end() {
        let mut source = Source::new(200, false).unwrap();
        assert_eq!(source.controller.begin_close(true), Err(Error::Wyoming));
        source.controller.reply_started();
        source.controller.played(true).unwrap();
        source.controller.listen_after_reply(Duration::from_secs(3)).unwrap();
        assert_eq!(source.controller.begin_close(false), Err(Error::Wyoming));
        source.controller.begin_close(true).unwrap();
        assert_eq!(source.controller.idle_deadline(), None);
        assert_close_rejects_activity(&mut source);
        assert_eq!(source.controller.finish_close(true), Err(Error::Wyoming));
        source.controller.microphone_ended();
        assert!(!source.controller.complete(true, true));
        assert_eq!(source.controller.finish_close(false), Err(Error::Wyoming));
        source.controller.finish_close(true).unwrap();
        assert!(source.controller.complete(true, true));
        assert_close_rejects_activity(&mut source);
        assert_eq!(source.controller.finish_close(true), Err(Error::Wyoming));
    }

    fn assert_close_rejects_activity(source: &mut Source) {
        assert!(!source.controller.accepts_audio());
        assert!(!source.controller.speaking());
        assert_eq!(source.resume_reply(false), Err(Error::Control));
        assert_eq!(
            source.controller.listen_after_reply(Duration::from_secs(3)),
            Err(Error::Input)
        );
        assert_eq!(source.controller.begin_close(true), Err(Error::Wyoming));
    }

    #[tokio::test(start_paused = true)]
    async fn session_controller_cancelled_close_never_writes_end_or_reports_completion() {
        let observer = Observer::default();
        let mut client = FakeConnector::new(observer.clone()).connect().await.unwrap();
        let mut events = client.events().unwrap();
        observer.wake("Computer", vec![]);
        let Some(LinkEvent::Wake(microphone)) = events.recv().await.unwrap() else {
            unreachable!()
        };
        let mut source = Source::new(200, false).unwrap();
        source.controller.reply_started();
        source.controller.played(true).unwrap();
        let result = close(
            &client,
            (&mut events, &mut Some(microphone)),
            &Port,
            &mut source,
            std::time::Duration::from_secs(1),
            std::future::ready(()),
            &mut |_| Ok(()),
        )
        .await;
        assert_eq!(result, Err(Error::Control));
        assert_eq!(observer.commands(), [Command::Connect]);
        assert!(!source.controller.complete(true, true));
        assert!(source.controller.ready_to_close(true, true));
    }

    #[tokio::test(start_paused = true)]
    async fn session_controller_listening_requires_settlement_and_renews_only_on_activity() {
        let controller = Controller::open(Instant::now(), None).unwrap();
        let interval = Duration::from_secs(3);
        assert_eq!(controller.listen_after_reply(interval), Err(Error::Input));
        controller
            .admit_response(Instant::now() + Duration::from_secs(10))
            .unwrap();
        controller.reply_started();
        controller.played(true).unwrap();
        assert_eq!(controller.listen_after_reply(Duration::ZERO), Err(Error::Input));
        let first = Instant::now();
        controller.listen_after_reply(interval).unwrap();
        assert_eq!(controller.idle_deadline(), Some(first + interval));
        assert!(!controller.accepts_audio());
        assert!(controller.ready_to_close(true, true));
        tokio::time::advance(Duration::from_secs(2)).await;
        controller.resume(false).unwrap();
        assert_eq!(controller.idle_deadline(), None);
        assert!(controller.accepts_audio());
        assert!(!controller.has_played());
        assert!(!controller.ready_to_close(true, true));
        assert_eq!(
            controller.replacement_deadline(),
            Ok(Instant::now() + Duration::from_secs(10))
        );
        controller.reply_started();
        controller.played(true).unwrap();
        controller.listen_after_reply(interval).unwrap();
        assert_eq!(controller.idle_deadline(), Some(first + Duration::from_secs(5)));
    }

    #[tokio::test(start_paused = true)]
    async fn session_controller_replacement_budget_is_bounded_and_requires_admission() {
        let controller = Controller::open(Instant::now(), None).unwrap();
        let start = Instant::now();
        assert_eq!(controller.replacement_deadline(), Err(Error::Input));
        for deadline in [start - Duration::from_secs(1), start] {
            assert_eq!(controller.admit_response(deadline), Err(Error::Deadline));
            assert_eq!(controller.replacement_deadline(), Err(Error::Input));
        }
        controller.admit_response(start + Duration::from_secs(10)).unwrap();
        tokio::time::advance(Duration::from_secs(9)).await;
        controller.reply_started();
        controller.cut();
        controller.cut_settled(false);
        let deadline = controller.replacement_deadline().unwrap();
        assert_eq!(deadline, start + Duration::from_secs(19));
        tokio::time::sleep_until(deadline).await;
        assert_eq!(start.elapsed(), Duration::from_secs(19));
    }

    #[tokio::test(start_paused = true)]
    async fn session_controller_explicit_end_precedes_capture_eof_and_failure_never_completes() {
        for (failure, input_ended) in [
            (None, false),
            (None, true),
            (Some(echo_link::Error::Timeout), false),
            (Some(echo_link::Error::Timeout), true),
        ] {
            let observer = Observer::default();
            let mut client = FakeConnector::new(observer.clone()).connect().await.unwrap();
            let mut events = client.events().unwrap();
            observer.wake("Computer", vec![]);
            let Some(LinkEvent::Wake(microphone)) = events.recv().await.unwrap() else {
                unreachable!()
            };
            let mut source = Source::new(200, false).unwrap();
            source.controller.reply_started();
            assert_eq!(source.controller.played(true), Ok(true));
            assert!(!source.controller.microphone_finished());
            if input_ended {
                source.controller.microphone_ended();
            }
            if let Some(error) = failure {
                observer.end_failure(error);
            }
            let result = close(
                &client,
                (&mut events, &mut Some(microphone)),
                &Port,
                &mut source,
                std::time::Duration::from_secs(1),
                std::future::pending(),
                &mut |_| Ok(()),
            )
            .await;
            if failure.is_none() {
                assert_eq!(result, Ok(()));
                assert!(source.controller.complete(true, true));
                assert_eq!(observer.commands(), vec![Command::Connect, Command::EndRun]);
            } else {
                assert_eq!(result, Err(Error::Deadline));
                assert!(!source.controller.complete(true, true));
                assert!(!source.controller.accepts_audio());
                assert_eq!(source.resume_reply(false), Err(Error::Control));
                assert_eq!(source.controller.begin_close(true), Err(Error::Wyoming));
                assert_eq!(observer.commands(), vec![Command::Connect]);
            }
        }
    }

    #[test]
    fn session_controller_requires_played_capture_eof_stop_and_mouth_drain() {
        let controller = Controller::open(Instant::now(), None).unwrap();
        controller.reply_started();
        assert!(!controller.complete(true, true));
        assert_eq!(controller.played(false), Err(Error::Wyoming));
        assert!(!controller.has_played());
        assert_eq!(controller.played(true), Ok(true));
        assert!(controller.ready_to_close(true, true));
        assert!(!controller.ready_to_close(false, true));
        assert!(!controller.ready_to_close(true, false));
        assert!(!controller.complete(true, true));
        controller.microphone_ended();
        controller.begin_close(true).unwrap();
        controller.finish_close(true).unwrap();
        assert!(!controller.complete(false, true));
        assert!(!controller.complete(true, false));
        assert!(controller.complete(true, true));
    }

    #[test]
    fn session_controller_late_cut_receipt_cannot_complete_replacement() {
        let controller = Controller::open(Instant::now(), None).unwrap();
        controller.reply_started();
        controller.cut();
        assert!(!controller.accepts_audio());
        controller.cut_settled(true);
        assert!(controller.retired());
        assert!(!controller.accepts_audio());
        controller.reply_started();
        controller.microphone_ended();
        assert_eq!(controller.played(false), Ok(false));
        assert!(!controller.complete(true, true));
        assert_eq!(controller.played(false), Err(Error::Wyoming));
        assert_eq!(controller.played(true), Ok(true));
        controller.begin_close(true).unwrap();
        controller.finish_close(true).unwrap();
        assert!(controller.complete(true, true));
    }

    #[test]
    fn session_controller_cut_after_played_does_not_steal_replacement_receipt() {
        let controller = Controller::open(Instant::now(), None).unwrap();
        controller.reply_started();
        assert_eq!(controller.played(true), Ok(true));
        controller.cut();
        assert!(!controller.complete(true, true));
        controller.cut_settled(true);
        assert_eq!(controller.pending_cut_receipts(), 0);
        assert!(!controller.has_played());
        controller.reply_started();
        assert_eq!(controller.played(true), Ok(true));
    }

    #[test]
    fn session_controller_speaks_only_between_reply_start_and_cut() {
        let controller = Controller::open(Instant::now(), None).unwrap();
        assert!(controller.accepts_audio());
        assert!(!controller.speaking());
        controller.reply_started();
        assert!(controller.speaking());
        controller.cut();
        assert!(!controller.speaking());
        controller.cut_settled(false);
        assert!(!controller.speaking());
        controller.reply_started();
        assert!(controller.speaking());
    }
}
