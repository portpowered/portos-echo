//! One run joins Codex control/media, device capture, paced reply and played receipt.
#[path = "device/call_audio.rs"]
mod call_audio;
#[path = "earcon/earcon.rs"]
mod earcon;
pub(crate) use earcon::connection;
#[path = "controls/prompts/prompts.rs"]
pub(crate) mod prompts;
#[path = "recovery/remote_admission.rs"]
mod remote_admission;
#[path = "recovery/retained_link.rs"]
mod retained_link;
#[path = "controls/session_controller.rs"]
mod session_controller;
use session_controller::run_opened;
#[path = "controls/session_tools.rs"]
mod session_tools;
#[path = "controls/tool_ledger.rs"]
mod tool_ledger;
#[path = "controls/tool_policy.rs"]
mod tool_policy;
mod voice_admission;
#[cfg(test)]
pub(crate) use voice_admission::endpoint_fixture;
#[path = "controls/voice_config.rs"]
mod voice_config;
#[cfg(test)]
pub(crate) use voice_config::{TEST_WAKE_TIME, call_instructions};
pub(crate) use voice_config::{endpoint_timestamp, wake_time_context};
#[path = "controls/voice_entry.rs"]
pub(crate) mod voice_entry;
mod voice_host;
#[path = "controls/voice_kill.rs"]
mod voice_kill;
#[path = "controls/voice_listen.rs"]
mod voice_listen;
#[path = "recovery/voice_recovery.rs"]
mod voice_recovery;
mod voice_runtime;
mod voice_session;
pub(crate) mod voice_source;
#[path = "controls/voice_tools.rs"]
mod voice_tools;
mod voice_view;
#[path = "recovery/voice_wait.rs"]
mod voice_wait;
pub use voice_admission::{ServeNotice, ServeOptions, serve};
pub use voice_config::Configured;
pub use voice_entry::execute_process;
pub use voice_host::{HostOptions, with_device};
pub use voice_runtime::{RuntimeCompletion, RuntimeOptions, execute, execute_with_settings};
pub use voice_session::{
    ConversationOptions, SessionNotice, SessionOptions, conversation, open_conversation, tool_conversation,
};
pub use voice_tools::RunnerSkills;
pub(crate) fn default_session_catalog() -> Result<echo_delegation::codex_dispatch::Catalog, crate::Error> {
    voice_tools::session_catalog(Vec::new(), &[])
}
#[cfg(test)]
pub(crate) use voice_tools::Art;
pub(crate) use voice_tools::Faces;
pub(crate) use voice_tools::normalize_skill_arguments;
#[cfg(test)]
#[path = "recovery/tests/quiescence.rs"]
pub(crate) mod quiescence;
#[cfg(test)]
mod voice_tests;

use crate::Error;
use crate::bridge_codex::{Event, MediaEvent};
use crate::bridge_speaker::{self, Speaker};
pub use echo_bridge_world::bridge_pacing::{BargeTrigger, Endpoint, FirstAudio, Heard, ReplyQuality};
use echo_link::{EchoLink, LinkEvent, LinkEvents, PlayOutcome, ReplySink};
use echo_media::PcmFrame;
use std::{future::Future, time::Duration};
use tokio::time::{Instant, timeout};
use voice_source::Source;
pub use voice_source::Stats;
pub enum WakeReply {
    None,
    Prompt,
    Loop,
}

/// The same run owner accepts production media and memory-only component ports.
pub trait VoicePort {
    /// Bind the run identity, preserving queued tools' original binding.
    fn bind_session(&mut self, _run: Option<std::sync::Arc<()>>) {}
    /// Work waiting for the reply and speaker receipt to settle.
    fn wake_pending(&self) -> bool {
        false
    }
    fn wake_ready(&self) -> impl Future<Output = ()> + use<Self> {
        std::future::pending()
    }
    /// Deliver one wake at the boundary. A speaking wake opens a response.
    fn deliver_wake(
        &mut self,
        _deadline: Instant,
        _cancelled: impl Future<Output = ()>,
    ) -> impl Future<Output = Result<WakeReply, Error>> {
        std::future::ready(Ok(WakeReply::None))
    }
    /// Bind Muse admission to the owning Wyoming run and its deadline.
    ///
    /// # Errors
    /// Returns an error if the current run cannot be read from its trace.
    fn start_muse_run(&mut self, _deadline: Instant) -> Result<(), Error> {
        Ok(())
    }
    fn finish_muse_run(&mut self) -> impl Future<Output = Result<(), Error>> {
        std::future::ready(Ok(()))
    }
    /// Deliver an applied `end_session` answer; interrupt the running delegated turn.
    fn flush_session_answer(&mut self) -> impl Future<Output = Result<(), Error>> {
        std::future::ready(Ok(()))
    }
    fn end_remote(&mut self) -> impl Future<Output = Result<(), Error>> {
        self.flush_session_answer()
    }
    /// A connection's sign-in waits for the phone: an idle session stays open.
    fn connect_waiting(&self) -> bool {
        false
    }
    /// The call is ending: end a waiting sign-in without the call's IO.
    fn finish_connections(&mut self) -> impl Future<Output = ()> {
        std::future::ready(())
    }
    /// # Errors
    /// The call must be active and the bounded media sender available.
    fn send(&self, frame: PcmFrame) -> Result<(), Error>;
    /// Queue a frame; false retains it with the caller when the sender is full.
    /// # Errors
    /// Same errors as `send`; unbounded ports always accept.
    fn try_send(&self, frame: PcmFrame) -> Result<bool, Error> {
        self.send(frame).map(|()| true)
    }
    /// Resolve once `try_send` can accept a frame. Never borrows the port.
    fn uplink_ready(&self) -> impl Future<Output = ()> + use<Self> {
        std::future::ready(())
    }
    fn next(&mut self) -> impl Future<Output = Result<MediaEvent, Error>>;
    /// Never wait for future audio. EOF/error must be an error, not an empty queue.
    fn ready_audio(&mut self) -> impl Future<Output = Result<Option<PcmFrame>, Error>>;
    /// Mark the interrupted media generation for retirement at replacement.
    fn retire_audio(&mut self) {}
    /// Cumulative RTP packets missing from the call's receive sequence.
    fn rtp_lost(&self) -> u64 {
        0
    }
    /// The run's microphone chunks arrive in `format`, for the call's trace.
    fn capture_format(&self, format: echo_link::PcmFormat) {
        let _ = format;
    }
}
pub enum Notice {
    EarconPlayed(Duration),
    Device(LinkEvent<()>),
    Transcript {
        role: String,
        text: String,
        done: bool,
    },
    /// A delegated turn is active during a gap in audible reply audio.
    Thinking,
    /// Audible reply audio reached the Echo's speaker.
    ReplyStarted,
    /// The speaker went quiet: the mouth closes until audio resumes.
    ReplyPaused,
    ReplyPlayed,
    LoopMicOpened,
    /// Per-reply counters while a persistent run retains capture.
    ReplySettled(Stats),
    SessionTool(session_tools::Receipt),
    Mark(voice_wait::Mark),
}

#[derive(Clone, Copy)]
pub struct Options {
    /// None retains the explicit one-reply boundary for existing callers.
    pub listen_timeout: Option<Duration>,
    pub session_max: Duration,
    pub reply_lead_ms: u16,
    pub response_deadline: Instant,
    pub played_timeout: Duration,
    pub muted: bool,
}

/// Run an already connected call without creating a second process or IO reader.
/// Success requires assistant transcript/done, local accepted-media drain, PCM
/// handoff, the device Played event AND the playback operation's Played result.
/// An admitted listen interval retains capture after each reply; ordered user
/// speech or assistant activity starts the next response window. Idle media
/// cannot renew it. None keeps the explicit one-reply lifetime.
///
/// # Errors
/// Tools without a dispatcher, unexpected wakes, EOF, cancellation and fixed deadlines fail closed.
/// Error cleanup requests a bounded cut. The host then awaits call and device close.
/// The host may retain a healthy call after the reply.
pub async fn run<L: EchoLink>(
    client: &L,
    events: &mut L::Events,
    microphone: <L::Events as LinkEvents>::Run,
    port: &mut impl VoicePort,
    options: Options,
    cancelled: impl Future<Output = ()>,
    observe: impl FnMut(Notice) -> Result<(), Error>,
) -> Result<Stats, Error> {
    run_opened(
        client,
        events,
        microphone,
        port,
        (options, Instant::now(), None),
        cancelled,
        observe,
    )
    .await
}

enum GenerationOutcome {
    Completed,
    Cut { receipt_owed: bool },
}

async fn generation<L: EchoLink>(
    client: &L,
    input: (&mut L::Events, &mut <L::Events as LinkEvents>::Run),
    port: &mut impl VoicePort,
    context: (
        &mut Source,
        &mut Option<crate::bridge_mcp::bridge_clock::receipt::VoiceDrain>,
    ),
    options: &Options,
    cancelled: impl Future<Output = ()>,
    observe: &mut impl FnMut(Notice) -> Result<(), Error>,
) -> Result<GenerationOutcome, Error> {
    let (events, microphone) = input;
    let (source, drain) = context;
    let speaker = Speaker::current();
    let (sink, reply) = bridge_speaker::channel(client);
    // Keep the producer alive until cut is acknowledged. Closing it first can
    // race the cut command with an ordinary audio-stop in the device owner.
    let mut sink = Some(sink);
    // Leave room for active media after the delegated waiting cutoff.
    let now = Instant::now();
    let grace = options.response_deadline.saturating_duration_since(now) + options.played_timeout;
    let budget = source.controller.playback_timeout(now, grace);
    let playback_result = std::cell::Cell::new(None);
    let playback_started = std::cell::Cell::new(false);
    let playback = async {
        earcon::idle().await?;
        let owner = speaker.claim(client).await;
        playback_started.set(true);
        let result = owner.play(reply, budget).await;
        playback_result.set(Some(result));
        result.map_err(Error::from).and_then(|outcome| match outcome {
            PlayOutcome::Played => Ok(()),
            PlayOutcome::Cut => Err(Error::Wyoming),
        })
    };
    tokio::pin!(playback);
    // Keep the voice driver out of the playback join's inline state.
    let producer = async {
        tokio::select! {
            biased;
            () = cancelled => Err(Error::Control),
            result = Box::pin(drive((client, events, microphone), port, (&speaker, &mut sink), (source, drain), options, observe)) => result,
        }
    };
    let Err(error) = tokio::try_join!(&mut playback, producer) else {
        return Ok(GenerationOutcome::Completed);
    };
    if error == Error::Wyoming {
        speaker.stop_all_clips();
        voice_source::playback_failure(source.failure, &error, source, sink.is_some(), playback_result.get());
    }
    if error == Error::Control {
        // Until reply Play opens, the earcon supervisor owns its own playback and receipt.
        let receipt_owed = playback_started.get();
        if receipt_owed {
            voice_source::cut_generation(
                client,
                playback.as_mut(),
                &playback_result,
                options.played_timeout,
                source,
                sink.is_some(),
            )
            .await?;
        }
        return Ok(GenerationOutcome::Cut { receipt_owed });
    }
    if playback_started.get() {
        let _ = timeout(Duration::from_secs(1), bridge_speaker::cut(client)).await;
    }
    Err(error)
}

async fn drive<L: EchoLink>(
    link: (&L, &mut L::Events, &mut <L::Events as LinkEvents>::Run),
    port: &mut impl VoicePort,
    (speaker, sink): (&Speaker, &mut Option<impl ReplySink>),
    (source, drain): (
        &mut Source,
        &mut Option<crate::bridge_mcp::bridge_clock::receipt::VoiceDrain>,
    ),
    options: &Options,
    observe: &mut impl FnMut(Notice) -> Result<(), Error>,
) -> Result<(), Error> {
    let (client, events, microphone) = link;
    let mut pending = None;
    let mut bed_due = Instant::now();
    let mut played = None;
    let mut loop_hold_changed = source.controller.loop_hold_changed();
    loop {
        if source.controller.cutting() {
            return Err(Error::Control);
        }
        voice_listen::think(client, source, observe).await?;
        let barge = source.barge_due();
        if source.reply.drained() && pending.is_none() && sink.is_some() {
            drop(sink.take());
            played = Some(Instant::now() + options.played_timeout);
        }
        if source.reply.drained() && pending.is_none() {
            source.reply.mouth_settle();
        }
        let (deadline, on_timeout) = voice_wait::deadline(source, played);
        tokio::select! {
            // Timeouts cannot be starved by a continuously ready peer.
            biased;
            () = crate::bridge_endpoint::voice::ending() => return voice_listen::remote_cut(port, source),
            duration = earcon::completed() => observe(Notice::EarconPlayed(duration))?,
            () = voice_listen::until(deadline) => voice_wait::expired(source, deadline, on_timeout)?,
            _ = loop_hold_changed.changed() => {},
            () = voice_listen::until(barge) => source.interrupt(port)?,
            () = voice_listen::until(source.reply.mouth_due()) => {
                if let Some(notice) = voice_listen::playout_notice(&source.reply, source.controller.dispatch_in_flight()) {
                    observe(notice)?;
                }
            },
            result = step(events, microphone, port, (speaker, sink.as_ref(), &mut bed_due), source, &mut pending, observe) => result?,
            () = async {
                match drain {
                    Some(drain) => drain.acknowledge().await,
                    None => std::future::pending().await,
                }
            }, if pending.is_none() => {},
        }
        if source
            .controller
            .ready_to_close(sink.is_none(), source.reply.mouth_due().is_none())
        {
            return Ok(());
        }
    }
}

async fn step<E: LinkEvents>(
    events: &mut E,
    microphone: &mut E::Run,
    port: &mut impl VoicePort,
    (speaker, sink, bed_due): (&Speaker, Option<&impl ReplySink>, &mut Instant),
    source: &mut Source,
    pending: &mut Option<echo_core_api::ReplyFrame>,
    observe: &mut impl FnMut(Notice) -> Result<(), Error>,
) -> Result<(), Error> {
    let uplink = port.uplink_ready();
    let allow_fade = !source.controller.dispatch_held();
    tokio::select! {
        // Setup-time speech arrives as one burst; send what the peer refused.
        () = uplink, if source.uplink_pending() => source.flush_uplink(port),
        event = events.recv() => match event {
            Ok(Some(event)) => device(&event, sink.is_none(), source, observe),
            Ok(None) => { source.failure = "events_eof"; Err(Error::Wyoming) },
            Err(error) => { source.failure = "events_recv"; Err(error.into()) },
        },
        frame = earcon::microphone(microphone), if !source.controller.microphone_finished() => {
            let frame = frame.map_err(|error| { source.failure = "microphone_recv"; Error::from(error) })?;
            if source.capture(frame, port)? {
                observe(Notice::Device(LinkEvent::MicrophoneDropped(1)))?;
            }
            Ok(())
        },
        () = voice_listen::until(source.silence_due()) => source.send_silence(port),
        event = port.next() => media(event?, port, source, observe).await,
        frame = source.reply.stage(allow_fade), if pending.is_none() && source.playable() => {
            *pending = frame;
            Ok(())
        },
        result = voice_listen::forward(speaker, sink, pending.as_ref()), if pending.is_some() => {
            let ducked = result.inspect_err(|_| { source.failure = "reply_send"; })?;
            *bed_due = Instant::now() + bridge_speaker::FRAME_DURATION;
            if pending.take().is_some() {
                source.wrote();
                bridge_speaker::submitted("reply")?;
            }
            source.stats.reply_sent += 1;
            source.stats.reply_ducked += u64::from(ducked);
            Ok(())
        },
        result = async {
            earcon::idle().await?;
            bridge_speaker::reply_bed(speaker, sink, *bed_due).await
        }, if pending.is_none() && sink.is_some() => {
            result?;
            *bed_due = Instant::now() + bridge_speaker::FRAME_DURATION;
            Ok(())
        },
    }
}

fn device<R>(
    event: &LinkEvent<R>,
    stopped: bool,
    source: &mut Source,
    observe: &mut impl FnMut(Notice) -> Result<(), Error>,
) -> Result<(), Error> {
    if earcon::receipt(event) {
        return Ok(());
    }
    let event = match event {
        LinkEvent::Played => {
            if !source.played(stopped)? {
                return Ok(());
            }
            LinkEvent::Played
        }
        LinkEvent::Mute(muted) => {
            // Repeated snapshots must not erase partial PCM or filter history.
            if source.muted != *muted {
                source.mute_uplink();
            }
            source.muted = *muted;
            observe(Notice::Device(LinkEvent::Mute(*muted)))?;
            return Ok(());
        }
        LinkEvent::MicrophoneDropped(count) => LinkEvent::MicrophoneDropped(*count),
        LinkEvent::Other => LinkEvent::Other,
        LinkEvent::StaleRemoteCapture | LinkEvent::RemoteCapture { .. } => LinkEvent::StaleRemoteCapture,
        LinkEvent::Wake(_) if crate::bridge_endpoint::remote_start::remote() => return Ok(()),
        LinkEvent::Wake(_) => {
            source.failure = "unexpected_wake";
            return Err(Error::Wyoming);
        }
    };
    observe(Notice::Device(event))
}

async fn media(
    event: MediaEvent,
    port: &mut impl VoicePort,
    source: &mut Source,
    observe: &mut impl FnMut(Notice) -> Result<(), Error>,
) -> Result<(), Error> {
    match event.into_parts() {
        (None, Some(frame)) => source.audio(&frame),
        (Some(Event::ReplyDone { text }), _) => {
            if !source.stale() {
                source.reply.caption(&text, true);
            }
            voice_listen::finish_reply(text, port, source, observe).await
        }
        (Some(Event::Transcript { role, text, done }), _) => {
            let text = if role == "user" {
                source.meter.endpoint(Instant::now(), Endpoint::UserTranscript);
                source.user_transcript(text, done)
            } else {
                if role == "assistant" && !done {
                    // An assistant utterance after a cut opens the next reply,
                    // whose audio plays: its text is captioned like any other.
                    source.spoke();
                    source.reply.caption(&text, false);
                }
                text
            };
            observe(Notice::Transcript { role, text, done })
        }
        (Some(Event::TurnStarted { .. }), _) => {
            source.meter.endpoint(Instant::now(), Endpoint::DelegatedTurn);
            source
                .controller
                .turn(|session| echo_core_api::SessionTurnEvent::DispatchStarted { session });
            Ok(())
        }
        (Some(Event::TurnCompleted { answered, .. }), _) => voice_listen::complete_turn(answered, port, source).await,
        (Some(Event::SpeechStarted), _) => {
            source.speech_started();
            Ok(())
        }
        (Some(Event::SpeechStopped), _) => {
            source.user_quiet();
            Ok(())
        }
        (Some(Event::Session(request)), _) => {
            session_tools::answer(request, &source.controller, observe)?;
            voice_listen::end_if_ended(port, source).await
        }
        // The tool session hands connection traffic to its owner first.
        (Some(Event::Other | Event::ReplyHandoff(_) | Event::ConnectLogin { .. } | Event::ConnectionReply(_)), _) => {
            Ok(())
        }
        (Some(Event::Closed | Event::Tool { .. }), _) | (None, None) => Err(Error::Unavailable),
    }
}
