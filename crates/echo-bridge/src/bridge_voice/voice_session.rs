//! One connected call spans wakes; every return awaits signaling/media cleanup.
pub(super) use super::session_controller::validate;
use super::{Notice, Options, Stats, VoicePort, run_opened};
use crate::bridge_world::{SessionPort, close_call, open_call};
use crate::{
    Error,
    bridge_codex::{Event, MediaCall, RetainedCall},
};
use echo_codex::{DynamicTool, codex_io::RpcIo};
use echo_link::{EchoLink, LinkEvent, LinkEvents};
use echo_media::MediaPeer;
use std::{future::Future, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::{Instant, timeout_at},
};

type SessionRequests = crate::bridge_codex::SessionWiring;

pub(super) const NO_ANSWER_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy)]
pub struct SessionOptions {
    /// None retains one reply per wake; Some retains capture between replies.
    pub listen_timeout: Option<Duration>,
    /// Ceiling for delegated waiting and listen grants from each run's opening.
    pub session_max: Duration,
    pub idle: Duration,
    pub response_timeout: Duration,
    pub played_timeout: Duration,
    pub reply_lead_ms: u16,
    pub muted: bool,
}

/// Observations contain no provider bodies, SDP or credentials.
pub enum SessionNotice {
    Connected,
    Started,
    Run(Notice),
    /// Capture EOF settled; this is independent of individual reply receipts.
    MicrophoneCompleted(Stats),
    /// One reply settled; capture and the run may remain active.
    ReplyCompleted(Stats),
    /// Explicit run end and capture EOF settled successfully.
    Completed(Stats),
}

pub struct ConversationOptions<'a> {
    pub call: crate::bridge_codex::Options<'a>,
    pub tools: Vec<DynamicTool>,
    pub deadline: Instant,
    pub session: SessionOptions,
}

impl<'o> super::ServeOptions<'o> {
    /// `texts` is the delegated turn's instructions, then the Live prompt.
    pub(super) fn conversation<'a>(&self, texts: (&'a str, &'a str), deadline: Instant) -> ConversationOptions<'a>
    where
        'o: 'a,
    {
        ConversationOptions {
            call: crate::bridge_codex::Options {
                instructions: texts.0,
                prompt: texts.1,
                model: self.call.model,
                effort: self.call.effort,
                speed: self.call.speed,
                time_zone: self.call.time_zone,
                web_search: self.call.web_search,
                exec_cwd: self.call.exec_cwd,
                connections: self.call.connections,
            },
            tools: self.tools.clone(),
            deadline,
            session: self.session,
        }
    }
}

/// Negotiate media on the host's initialized IO and drive its admitted wake.
/// Connected is emitted only after signaling AND media readiness. Cancellation
/// takes priority over admission; every return awaits call/media cleanup. The
/// host must still close the device and reap its supervisor after this returns.
///
/// # Errors
/// Startup, observation and conversation failures retain their original cause
/// after cleanup. No restart, legacy fallback or call replay is attempted.
pub async fn open_conversation<L, R, W, P>(
    device: (&L, &mut L::Events, <L::Events as LinkEvents>::Run),
    io: &mut RpcIo<R, W>,
    peer: P,
    options: ConversationOptions<'_>,
    cancelled: impl Future<Output = ()>,
    observe: impl FnMut(SessionNotice) -> Result<(), Error>,
) -> Result<u64, Error>
where
    L: EchoLink,
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    P: MediaPeer,
{
    open_traced(device, io, peer, (options, None, Instant::now()), cancelled, observe).await
}

pub(super) async fn open_traced<L, R, W, P>(
    mut device: (&L, &mut L::Events, <L::Events as LinkEvents>::Run),
    io: &mut RpcIo<R, W>,
    peer: P,
    options: (ConversationOptions<'_>, Option<crate::bridge_trace::Trace>, Instant),
    cancelled: impl Future<Output = ()>,
    mut observe: impl FnMut(SessionNotice) -> Result<(), Error>,
) -> Result<u64, Error>
where
    L: EchoLink,
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    P: MediaPeer,
{
    let (mut options, trace, opened) = options;
    let mut call = MediaCall::new(io, peer);
    tokio::pin!(cancelled);
    let work = async {
        // Refuse an already expired deadline before generating an offer or RPC.
        let run = super::earcon::negotiating(
            device.1,
            super::earcon::capture_during(&mut device.2, async {
                tokio::select! {
                    biased;
                    () = cancelled.as_mut() => Err(Error::Control),
                    () = crate::bridge_endpoint::voice::ending() => Err(Error::Control),
                    result = async {
                        if Instant::now() >= options.deadline { return Err(Error::Deadline); }
                        validate(&options.session)?;
                        if let Some(trace) = trace { call.trace_setup(trace)?; }
                        open_call(
                            opened, options.session.listen_timeout, options.session.session_max, options.session.response_timeout,
                            crate::bridge_endpoint::remote_start::open(&mut call, &options.call, options.tools, options.deadline),
                        ).await
                    } => result,
                }
            }),
            &mut observe,
        )
        .await?;
        observe(SessionNotice::Connected)?;
        drive(
            device,
            &mut call,
            (&mut options.session, opened, Some(run)),
            cancelled.as_mut(),
            &mut observe,
        )
        .await
    };
    let result = work.await;
    // Also covers a cancelled start and a failed Connected observer. The
    // conversation's own completed cleanup is idempotent here.
    let cleanup = close_call(call.close(Instant::now() + Duration::from_secs(2))).await;
    settled(result, cleanup)
}

/// Drive an already connected call, beginning with its admitted microphone run.
/// The caller publishes Connected only after `MediaCall::start` has succeeded.
/// A healthy played reply retains the call until the next wake or idle expiry.
/// Expiry wins over a wake at equality; muted wakes cannot renew the deadline.
/// Idle media is drained and never forwarded into a later run.
///
/// All returns, including cancellation and observer errors, await call stop and
/// media close. The caller still owns device close and supervisor reaping.
/// Pass cancellation here, inside the host callback, to permit graceful stop
/// before the host drops the IO borrower. No tools are executed by this owner.
///
/// # Errors
/// Invalid durations, failed run/control/media/device, cancellation, unexpected
/// tool requests or cleanup failure. No automatic restart or replay occurs.
pub async fn conversation<L, R, W, P>(
    device: (&L, &mut L::Events, <L::Events as LinkEvents>::Run),
    call: &mut MediaCall<'_, R, W, P>,
    mut options: SessionOptions,
    cancelled: impl Future<Output = ()>,
    mut observe: impl FnMut(SessionNotice) -> Result<(), Error>,
) -> Result<u64, Error>
where
    L: EchoLink,
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    P: MediaPeer,
{
    tokio::pin!(cancelled);
    let work = async {
        validate(&options)?;
        drive(
            device,
            call,
            (&mut options, Instant::now(), None),
            cancelled.as_mut(),
            &mut observe,
        )
        .await
    };
    let result = work.await;
    // This cleanup is deliberately outside the cancelled operation. A ready
    // cancellation or observer error must not drop an active media owner.
    let cleanup = close_call(call.close(Instant::now() + Duration::from_secs(2))).await;
    settled(result, cleanup)
}

/// Drive a connected call through the same run and idle owner with tool dispatch.
/// Advertise `catalog.tools()` when starting `call`; the supplied host owns MCP
/// authorization, confirmation and durable effect policy. The supplied daily
/// budget survives calls; the caller checks it before opening a new call.
/// Pending dispatch is cancelled before awaited call/media cleanup on every exit.
/// # Errors
/// Invalid dispatcher/session configuration, tool transport, device, observation,
/// cancellation and bounded cleanup failures retain the voice owner's categories.
pub async fn tool_conversation<L, R, W, P, H>(
    device: (&L, &mut L::Events, <L::Events as LinkEvents>::Run),
    call: &mut MediaCall<'_, R, W, P>,
    tools: (
        H,
        echo_delegation::codex_dispatch::Catalog,
        crate::bridge_codex::ToolBudget,
    ),
    options: SessionOptions,
    cancelled: impl Future<Output = ()>,
    observe: impl FnMut(SessionNotice) -> Result<(), Error>,
) -> Result<u64, Error>
where
    L: EchoLink,
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    P: MediaPeer,
    H: echo_agent_api::ToolHost + 'static,
{
    session_conversation(
        device,
        call,
        tools,
        None,
        (options, Instant::now(), None),
        cancelled,
        observe,
    )
    .await
}

/// Production composes a host that forwards session tool requests to this
/// same run owner through `requests`.
pub(super) async fn session_conversation<L, R, W, P, H>(
    device: (&L, &mut L::Events, <L::Events as LinkEvents>::Run),
    call: &mut MediaCall<'_, R, W, P>,
    tools: (
        H,
        echo_delegation::codex_dispatch::Catalog,
        crate::bridge_codex::ToolBudget,
    ),
    requests: Option<SessionRequests>,
    (mut options, opened, run): (SessionOptions, Instant, Option<SessionPort>),
    cancelled: impl Future<Output = ()>,
    mut observe: impl FnMut(SessionNotice) -> Result<(), Error>,
) -> Result<u64, Error>
where
    L: EchoLink,
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    P: MediaPeer,
    H: echo_agent_api::ToolHost + 'static,
{
    let work = async {
        validate(&options)?;
        let (host, catalog, budget) = tools;
        let mut session = crate::bridge_codex::ToolSession::new(call, host, catalog, budget)?;
        if let Some(wiring) = requests {
            session = session.wired(wiring);
        }
        let result = drive(
            device,
            &mut session,
            (&mut options, opened, run),
            cancelled,
            &mut observe,
        )
        .await;
        // Nothing may wait for a phone once the call is gone.
        super::VoicePort::finish_connections(&mut session).await;
        if result == Err(Error::SessionCeiling) {
            // Record the expiry before cleanup drops dispatch and closes the call.
            session.trace_deadline();
        }
        result
    };
    let result = work.await;
    // Drop the retained dispatch borrower before stopping its call generation.
    let cleanup = close_call(call.close(Instant::now() + Duration::from_secs(2))).await;
    settled(result, cleanup)
}

pub(super) fn settled(result: Result<u64, Error>, cleanup: Result<(), Error>) -> Result<u64, Error> {
    if result.is_err()
        && cleanup.is_ok()
        && let Some(voice) = crate::bridge_endpoint::voice::Voice::current().filter(|voice| voice.park_opening())
    {
        voice.reopen_failed();
    }
    // A kill may resume only after successful cleanup. Preserve other original
    // failures, but never normalize cancellation over an unsuccessful stop.
    if matches!(result, Err(Error::Control | Error::SessionCeiling)) {
        cleanup.and(result)
    } else {
        result.and_then(|completed| cleanup.map(|()| completed))
    }
}

pub(super) async fn peer_created(
    peer: &mut impl MediaPeer,
    trace: &mut Option<crate::bridge_trace::Trace>,
) -> Result<(), Error> {
    if let Some(trace) = trace
        && let Err(error) = trace.record("call.peer_created", None, serde_json::json!({}))
    {
        let _ = peer.close().await;
        return Err(error);
    }
    Ok(())
}

async fn drive<L: EchoLink>(
    device: (&L, &mut L::Events, <L::Events as LinkEvents>::Run),
    call: &mut impl RetainedCall,
    (options, mut opened, mut run): (&mut SessionOptions, Instant, Option<SessionPort>),
    cancelled: impl Future<Output = ()>,
    observe: &mut impl FnMut(SessionNotice) -> Result<(), Error>,
) -> Result<u64, Error> {
    let (client, events, mut microphone) = device;
    tokio::pin!(cancelled);
    let mut completed = 0_u64;
    loop {
        let deadline = Instant::now()
            .checked_add(options.response_timeout)
            .ok_or(Error::Input)?;
        deadline.checked_add(options.played_timeout).ok_or(Error::Input)?;
        observe(SessionNotice::Started)?;
        if completed > 0 {
            super::earcon::start()?;
        }
        // The camera view streams in the run only; the call traces each phase.
        call.run_open(true).await?;
        let stats = run_opened(
            client,
            events,
            microphone,
            call,
            (
                Options {
                    listen_timeout: options.listen_timeout,
                    session_max: options.session_max,
                    response_deadline: deadline,
                    played_timeout: options.played_timeout,
                    reply_lead_ms: options.reply_lead_ms,
                    muted: options.muted,
                },
                opened,
                run.take(),
            ),
            cancelled.as_mut(),
            |notice| project_reply(notice, &mut options.muted, observe),
        )
        .await;
        let closed = call.run_open(false).await;
        let stats = stats.and_then(|stats| closed.map(|()| stats))?;
        if crate::bridge_endpoint::voice::close_requested() {
            // A remote end retires the call before the next wake can borrow it.
            options.idle = Duration::ZERO;
        }
        completed = completed.checked_add(1).ok_or(Error::Unavailable)?;
        observe(SessionNotice::MicrophoneCompleted(stats.clone()))?;
        if options.listen_timeout.is_none() {
            observe(SessionNotice::ReplyCompleted(stats.clone()))?;
        }
        observe(SessionNotice::Completed(stats))?;
        if crate::bridge_endpoint::voice::Voice::current().is_some_and(|voice| voice.has_park()) {
            return Ok(completed);
        }
        if super::prompts::changed() {
            // Retire this call so the next wake reads the new prompt.
            return Ok(completed);
        }
        let expires = Instant::now().checked_add(options.idle);
        let idle = wait(events, call, expires, &mut options.muted, cancelled.as_mut(), observe);
        let next = crate::bridge_speaker::Speaker::idle_scope(client, Box::pin(idle)).await?;
        let Some(next) = next else {
            return Ok(completed);
        };
        microphone = next;
        opened = Instant::now();
        prepare_wake(call, options.response_timeout, cancelled.as_mut()).await?;
    }
}

async fn prepare_wake(
    call: &mut impl RetainedCall,
    budget: Duration,
    cancelled: impl Future<Output = ()>,
) -> Result<(), Error> {
    tokio::pin!(cancelled);
    let deadline = Instant::now().checked_add(budget).ok_or(Error::Input)?;
    call.refresh_wake_time(deadline, cancelled.as_mut()).await?;
    // The preceding reply's late PCM can arrive while admitting the wake.
    tokio::select! {
        biased;
        () = cancelled.as_mut() => Err(Error::Control),
        result = timeout_at(deadline, clear_idle(call)) => result.map_err(|_| Error::Deadline)?,
    }
}

fn project_reply(
    notice: Notice,
    muted: &mut bool,
    observe: &mut impl FnMut(SessionNotice) -> Result<(), Error>,
) -> Result<(), Error> {
    match notice {
        Notice::ReplySettled(stats) => observe(SessionNotice::ReplyCompleted(stats)),
        Notice::Device(LinkEvent::Mute(value)) => {
            *muted = value;
            observe(SessionNotice::Run(Notice::Device(LinkEvent::Mute(value))))
        }
        notice => observe(SessionNotice::Run(notice)),
    }
}

async fn wait<E: LinkEvents>(
    events: &mut E,
    call: &mut impl VoicePort,
    expires: Option<Instant>,
    muted: &mut bool,
    cancelled: impl Future<Output = ()>,
    observe: &mut impl FnMut(SessionNotice) -> Result<(), Error>,
) -> Result<Option<E::Run>, Error> {
    tokio::pin!(cancelled);
    loop {
        tokio::select! {
            biased;
            () = cancelled.as_mut() => return Err(Error::Control),
            () = crate::bridge_settings::settings_restart::requested() => return Ok(None),
            () = crate::bridge_settings::account_voice::waiting() => return Ok(None),
            () = crate::bridge_endpoint::voice::start_waiting() => return Ok(None),
            () = expiry(expires) => return Ok(None),
            result = idle_step(events, call, muted, observe) => {
                if let Some(run) = result? { return Ok(Some(run)); }
            }
        }
        // Bound ready-event bursts so the enclosing host can observe shutdown.
        tokio::task::yield_now().await;
    }
}

async fn idle_step<E: LinkEvents>(
    events: &mut E,
    call: &mut impl VoicePort,
    muted: &mut bool,
    observe: &mut impl FnMut(SessionNotice) -> Result<(), Error>,
) -> Result<Option<E::Run>, Error> {
    // Device traffic must not starve the app-server pipes or media worker.
    tokio::select! {
        event = events.recv() => match event?.ok_or(Error::Wyoming)? {
            LinkEvent::Wake(run) if !*muted => return Ok(Some(run)),
            LinkEvent::Played => { crate::bridge_speaker::Speaker::idle_played(); }
            LinkEvent::Wake(_) | LinkEvent::Other => (),
            LinkEvent::StaleRemoteCapture | LinkEvent::RemoteCapture { .. } => {
                observe(SessionNotice::Run(Notice::Device(LinkEvent::StaleRemoteCapture)))?;
            }
            LinkEvent::Mute(value) => {
                *muted = value;
                observe(SessionNotice::Run(Notice::Device(LinkEvent::Mute(value))))?;
            }
            LinkEvent::MicrophoneDropped(count) => {
                observe(SessionNotice::Run(Notice::Device(LinkEvent::MicrophoneDropped(count))))?;
            }
        },
        event = call.next() => match event?.into_parts().0 {
            Some(Event::Session(request)) => {
                super::session_tools::inactive(request, |notice| observe(SessionNotice::Run(notice)))?;
            }
            Some(Event::Closed | Event::Tool { .. }) => return Err(Error::Unavailable),
            // Neither an idle transcript nor old PCM starts a new reply.
            Some(_) | None => (),
        },
    }
    Ok(None)
}

async fn expiry(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

async fn clear_idle(call: &mut impl VoicePort) -> Result<(), Error> {
    while call.ready_audio().await?.is_some() {
        tokio::task::yield_now().await;
    }
    Ok(())
}

#[cfg(test)]
#[path = "controls/tests/voice_restart_session.rs"]
mod restart_tests;
