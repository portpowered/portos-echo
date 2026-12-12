//! Idle supervision and first-wake admission on the authenticated IO borrower.
use super::{
    Notice, SessionNotice, SessionOptions,
    remote_admission::{self, Admission},
    voice_kill::Gate,
};
use crate::{Error, bridge_codex, bridge_endpoint::voice::Voice};
use echo_codex::{DynamicTool, codex_io::RpcIo, codex_protocol::Message};
use echo_link::{EchoLink, LinkEvent, LinkEvents};
use echo_media::MediaPeer;
use futures_util::{FutureExt as _, future::FusedFuture as _};
use std::{future::Future, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::{Instant, timeout, timeout_at},
};

type DeviceRun<L> = <<L as EchoLink>::Events as LinkEvents>::Run;
type Context<'a, R> = (
    Option<&'a mut super::voice_tools::Tools>,
    Option<crate::bridge_trace::Trace>,
    bool,
    Option<&'a super::voice_kill::Termination>,
    Option<remote_admission::Options<R>>,
);

#[derive(Clone)]
pub struct ServeOptions<'a> {
    pub kill_path: Option<&'a std::path::Path>,
    pub call: bridge_codex::Options<'a>,
    pub tools: Vec<DynamicTool>,
    pub session: SessionOptions,
    pub connect_timeout: Duration,
}

/// Ready means authenticated device readiness, never media connectivity.
pub enum ServeNotice {
    Ready,
    Kill(bool),
    Listening,
    Probe,
    /// An idle probe returned a failure before the borrower left its wait.
    ProbeFailed,
    /// The run ended without a reply; the device was told and service continues.
    Unanswered {
        reason: &'static str,
    },
    Device(LinkEvent<()>),
    Session(SessionNotice),
}

/// Serve successive conversations inside `with_device`'s authenticated callback.
/// Take device events once and keep driving process IO before the first wake
/// and between calls. A new peer is created only for an unmuted admitted wake;
/// the conversation retains it across replies until its idle timeout.
///
/// Cancellation must be forwarded here from the host's watch receiver. Active
/// call/media cleanup is awaited before returning to device close/child reaping.
/// A failed conversation terminates this borrower; no replay occurs. The
/// runtime owner replaces the whole authenticated generation.
///
/// # Errors
/// Fixed device/control/media/observer failures and invalid budgets. The caller
/// must await the outer authenticated host even on failure or cancellation.
pub async fn serve<L, R, W, P>(
    client: &mut L,
    io: &mut RpcIo<R, W>,
    options: ServeOptions<'_>,
    peer: impl AsyncFnMut() -> Result<P, Error>,
    cancelled: impl Future<Output = ()>,
    observe: impl FnMut(ServeNotice) -> Result<(), Error>,
) -> Result<(), Error>
where
    L: EchoLink,
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    P: MediaPeer,
{
    Box::pin(service(
        client,
        io,
        options,
        peer,
        cancelled,
        observe,
        (None, None, false, None, None),
    ))
    .await
}

pub(super) async fn service<L, R, W, P>(
    client: &mut L,
    io: &mut RpcIo<R, W>,
    options: ServeOptions<'_>,
    peer: impl AsyncFnMut() -> Result<P, Error>,
    cancelled: impl Future<Output = ()>,
    mut observe: impl FnMut(ServeNotice) -> Result<(), Error>,
    context: Context<'_, DeviceRun<L>>,
) -> Result<(), Error>
where
    L: EchoLink,
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    P: MediaPeer,
{
    validate_service(&options)?;
    let endpoint = context.4.as_ref().and_then(|_| Voice::current());
    if let Some(endpoint) = &endpoint {
        endpoint.seed_mute(options.session.muted);
    }
    let publish = |notice| {
        if let Some(endpoint) = &endpoint {
            endpoint.observe(&notice)?;
        }
        observe(notice)
    };
    let events = client.events()?;
    let earcon = context.2;
    let timers = context.0.as_ref().and_then(|tools| tools.timers.clone());
    let work = Box::pin(service_loop(
        client,
        events,
        io,
        options,
        (peer, cancelled),
        publish,
        (context, endpoint.as_ref()),
    ));
    let work = super::earcon::scope(client, earcon, async {
        let result = work.await;
        crate::bridge_speaker::Speaker::current().stop_all_clips();
        result
    });
    let result = if let Some(endpoint) = &endpoint {
        let work = Box::pin(crate::bridge_wake::cron::scope(
            timers.map(|timers| (timers, endpoint)),
            work,
        ));
        Box::pin(endpoint.with_speaker(client, work)).await
    } else {
        work.await
    };
    if let Some(endpoint) = &endpoint {
        endpoint.unavailable();
    }
    result
}

async fn service_loop<L, R, W, P>(
    client: &L,
    mut events: L::Events,
    io: &mut RpcIo<R, W>,
    mut options: ServeOptions<'_>,
    (mut peer, cancelled): (impl AsyncFnMut() -> Result<P, Error>, impl Future<Output = ()>),
    mut publish: impl FnMut(ServeNotice) -> Result<(), Error>,
    (context, endpoint): (Context<'_, DeviceRun<L>>, Option<&Voice>),
) -> Result<(), Error>
where
    L: EchoLink,
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    P: MediaPeer,
{
    let (mut tools, trace, _, termination, remote) = context;
    let wake_failure = super::earcon::failed();
    let cancelled = async {
        tokio::select! {
            () = cancelled => (),
            () = wake_failure => (),
        }
    }
    .fuse();
    tokio::pin!(cancelled);
    let mut gate = Gate::new(options.kill_path);
    loop {
        gate.sync(&mut publish)?;
        publish(ServeNotice::Ready)?;
        let admission = select_admission(
            client,
            &mut events,
            io,
            (&mut options.session.muted, &mut gate),
            endpoint.zip(remote.as_ref()),
            cancelled.as_mut(),
            &mut publish,
        );
        let idle = super::connection::idle_scope(client, Box::pin(admission));
        let Some(admission) = crate::bridge_speaker::Speaker::idle_scope(client, Box::pin(idle)).await? else {
            return Ok(());
        };
        let stopped = std::cell::Cell::new(false);
        let killed = std::cell::Cell::new(false);
        let lease = admission.remote.as_ref().map(|remote| remote.lease.clone());
        let opening_park = endpoint.is_some_and(Voice::park_opening);
        let (result, settlement) = Box::pin(serve_admitted(
            (client, &mut events, admission),
            io,
            &mut options,
            &mut peer,
            gate.cancel(remote_admission::stop(cancelled.as_mut(), lease, &stopped), &killed),
            &mut publish,
            (tools.as_deref_mut(), trace.clone()),
        ))
        .await;
        if let Some(settled) = settlement {
            // Keep Cron alive to commit the decision, while allowing shutdown
            // to leave the in-flight claim on disk for recovery.
            tokio::select! {
                biased;
                () = async {
                    if !cancelled.is_terminated() {
                        cancelled.as_mut().await;
                    }
                } => return result,
                _ = settled => {}
            }
        }
        if killed.get()
            && let Some(termination) = termination
        {
            termination.trip();
        }
        super::voice_kill::settle_admission(
            client,
            io,
            result,
            (killed.get(), stopped.get(), opening_park),
            endpoint,
            &mut gate,
            &mut publish,
        )
        .await?;
    }
}

async fn serve_admitted<L, R, W, P>(
    (client, events, admission): (&L, &mut L::Events, Admission<DeviceRun<L>>),
    io: &mut RpcIo<R, W>,
    options: &mut ServeOptions<'_>,
    peer: &mut impl AsyncFnMut() -> Result<P, Error>,
    cancelled: impl Future<Output = ()>,
    observe: &mut impl FnMut(ServeNotice) -> Result<(), Error>,
    (tools, trace): (
        Option<&mut super::voice_tools::Tools>,
        Option<crate::bridge_trace::Trace>,
    ),
) -> (Result<(), Error>, Option<tokio::sync::oneshot::Receiver<()>>)
where
    L: EchoLink,
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    P: MediaPeer,
{
    let (listen, idle) = (options.session.listen_timeout, options.session.idle);
    if !admission.followup {
        options.session.listen_timeout = None;
    }
    if admission.remote.is_some() {
        options.session.idle = Duration::ZERO;
    }
    let work = Box::pin(admitted(
        (client, events, admission.microphone),
        io,
        options,
        peer,
        cancelled,
        observe,
        (tools, super::voice_config::wake_time, trace),
    ));
    let result = match admission.remote {
        Some(run) => run.with_loop_listen(listen).scope(work).await,
        None => (work.await, None),
    };
    (options.session.listen_timeout, options.session.idle) = (listen, idle);
    result
}

#[path = "earcon/connect/admission.rs"]
mod idle_admission;
use idle_admission::select_admission;

pub(super) async fn report_run_end(
    client: &impl EchoLink,
    result: Result<(), Error>,
    observe: &mut impl FnMut(ServeNotice) -> Result<(), Error>,
) -> Result<(), Error> {
    let reason = match result {
        Err(Error::SessionCeiling) => "session_ceiling",
        Err(Error::NoResponse) => "no_response",
        other => return other,
    };
    client.fail_run(echo_link::RunFailure::Unavailable).await?;
    observe(ServeNotice::Unanswered { reason })
}

fn validate_service(options: &ServeOptions<'_>) -> Result<(), Error> {
    super::voice_session::validate(&options.session)?;
    if options.connect_timeout.is_zero() || Instant::now().checked_add(options.connect_timeout).is_none() {
        return Err(Error::Input);
    }
    Ok(())
}

async fn admitted<L, R, W, P>(
    mut device: (&L, &mut L::Events, <L::Events as LinkEvents>::Run),
    io: &mut RpcIo<R, W>,
    options: &mut ServeOptions<'_>,
    peer: &mut impl AsyncFnMut() -> Result<P, Error>,
    cancelled: impl Future<Output = ()>,
    observe: &mut impl FnMut(ServeNotice) -> Result<(), Error>,
    context: (
        Option<&mut super::voice_tools::Tools>,
        impl FnOnce() -> std::time::SystemTime,
        Option<crate::bridge_trace::Trace>,
    ),
) -> Result<(), Error>
where
    L: EchoLink,
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    P: MediaPeer,
{
    let (mut tools, clock, mut trace) = context;
    let opened = Instant::now();
    tokio::pin!(cancelled);
    if let Some(tools) = &mut tools {
        tools.budget.check_call()?;
        tools.offer_screen().await;
    }
    announce_admission(observe)?;
    let deadline = Instant::now()
        .checked_add(options.connect_timeout)
        .ok_or(Error::Input)?;
    let mut setup_observer = |notice| observe(ServeNotice::Session(notice));
    let (mut media, instructions) = tokio::select! {
        biased;
        () = cancelled.as_mut() => Err(Error::Control),
        () = crate::bridge_endpoint::voice::ending() => Err(Error::Control),
        result = super::earcon::negotiating(device.1, super::earcon::capture_during(&mut device.2, async {
            let instructions = admitted_instructions(&options.call, tools.as_deref(), clock, &mut trace)?;
            let media = timeout_at(deadline, peer()).await.map_err(|_| Error::Deadline)??;
            Ok::<_, Error>((media, instructions))
        }), &mut setup_observer) => result,
    }
    .inspect_err(|_| crate::bridge_wake::park::resume_failed())?;
    super::voice_session::peer_created(&mut media, &mut trace).await?;
    let options_call = options.conversation((&instructions.0, &instructions.1), deadline);
    let mut observer = |notice| {
        if let SessionNotice::Run(Notice::Device(LinkEvent::Mute(value))) = &notice {
            options.session.muted = *value;
        }
        observe(ServeNotice::Session(notice))
    };
    let (link, config) = (device.0, options.call.connections);
    if let Some(tools) = tools {
        let call = super::voice_tools::conversation(
            device,
            io,
            media,
            (options_call, tools, opened),
            cancelled.as_mut(),
            &mut observer,
        );
        return Box::pin(super::call_audio::around(link, config, trace, Box::pin(call)))
            .await
            .map(|_| ());
    }
    let call = super::voice_session::open_traced(
        device,
        io,
        media,
        (options_call, trace.clone(), opened),
        cancelled.as_mut(),
        &mut observer,
    );
    Box::pin(super::call_audio::around(link, config, trace, Box::pin(call)))
        .await
        .map(|_| ())
}

fn announce_admission(observe: &mut impl FnMut(ServeNotice) -> Result<(), Error>) -> Result<(), Error> {
    observe(ServeNotice::Listening)?;
    if !crate::bridge_endpoint::remote_start::remote() {
        super::earcon::start()?;
    }
    Ok(())
}

fn admitted_instructions(
    call: &bridge_codex::Options<'_>,
    tools: Option<&super::voice_tools::Tools>,
    clock: impl FnOnce() -> std::time::SystemTime,
    trace: &mut Option<crate::bridge_trace::Trace>,
) -> Result<(String, String), Error> {
    let prompts = super::prompts::snapshot(call.instructions, call.prompt, trace)?;
    // A call with tools advertises end_session, so it carries its guidance.
    let (mut runner, mut voice) = super::voice_config::session_guidance(prompts, tools.is_some());
    if call
        .connections
        .is_some_and(|config| config.live.mode == echo_config::LiveMode::Chatgpt && config.home.is_some())
    {
        runner.push_str("\nTo edit a photo you just took, call image_gen with `num_last_images_to_include: 1` and no `referenced_image_paths`, straight after the snapshot; then show the saved image with `screen_render`.");
    }
    let (now, zone) = (clock(), call.time_zone);
    let mut runner = super::voice_config::call_instructions(&runner, now, zone)?;
    if let Some(tools) = tools {
        tools.append_guidance(&mut runner, &mut voice);
    }
    Ok((runner, super::voice_config::call_instructions(&voice, now, zone)?))
}

async fn wait<L: EchoLink, R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    client: &L,
    events: &mut L::Events,
    io: &mut RpcIo<R, W>,
    policy: (&mut bool, &mut Gate<'_>),
    cancelled: impl Future<Output = ()>,
    observe: &mut impl FnMut(ServeNotice) -> Result<(), Error>,
) -> Result<Option<<L::Events as LinkEvents>::Run>, Error> {
    let (muted, gate) = policy;
    tokio::pin!(cancelled);
    let mut poll = tokio::time::interval(Duration::from_millis(20));
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // Preserve one in-flight probe across device/control activity. Device
    // recovery belongs to the adapter; a failed probe ends this borrower.
    let probe = probe(client);
    tokio::pin!(probe);
    let mut killed = gate.sync(observe)?;
    let idle_owner = super::connection::Idle::available(*muted || killed);
    loop {
        tokio::select! {
            biased;
            () = cancelled.as_mut() => return Err(Error::Control),
            () = crate::bridge_settings::settings_restart::requested() => return Ok(None),
            result = async {
                tokio::select! {
                    _ = poll.tick() => { killed = gate.sync(observe)?; idle_owner.update(*muted || killed); },
                    result = &mut probe => {
                        if let Err(error) = result {
                            observe(ServeNotice::ProbeFailed)?;
                            return Err(error);
                        }
                        observe(ServeNotice::Probe)?;
                        probe.set(self::probe(client));
                    },
                    event = io.next_event() => idle_message(io, event.map_err(bridge_codex::rpc_error)?)?,
                    // Settings' account voice read or explicit pick, between conversations.
                    job = crate::bridge_settings::account_voice::next() => job.serve(io).await,
                    event = events.recv() => match event?.ok_or(Error::Wyoming)? {
                        LinkEvent::Wake(run) => {
                            if gate.sync(observe)? {
                                client.fail_run(echo_link::RunFailure::KillSwitch).await?;
                            } else if !*muted { return Ok(Some(run)); }
                        },
                        LinkEvent::Played => { super::earcon::receipt(&LinkEvent::<()>::Played); },
                        LinkEvent::Other => (),
                        LinkEvent::StaleRemoteCapture | LinkEvent::RemoteCapture { .. } => {
                            observe(ServeNotice::Device(LinkEvent::StaleRemoteCapture))?;
                        }
                        LinkEvent::Mute(value) => {
                            *muted = value;
                            idle_owner.update(value || killed);
                            observe(ServeNotice::Device(LinkEvent::Mute(value)))?;
                        }
                        LinkEvent::MicrophoneDropped(count) => observe(ServeNotice::Device(LinkEvent::MicrophoneDropped(count)))?,
                    },
                }
                Ok::<_, Error>(None)
            } => if let Some(run) = result? { return Ok(Some(run)); },
        }
        tokio::task::yield_now().await;
    }
}

fn idle_message<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    io: &mut RpcIo<R, W>,
    message: Message,
) -> Result<(), Error> {
    if let Message::Request { id, .. } = message {
        // No thread/turn has been admitted: never execute an unsolicited tool.
        io.respond(&id, &serde_json::json!({"contentItems":[],"success":false}))
            .map_err(bridge_codex::rpc_error)?;
    }
    Ok(())
}

async fn probe(client: &impl EchoLink) -> Result<(), Error> {
    tokio::time::sleep(Duration::from_secs(1)).await;
    timeout(Duration::from_secs(5), client.probe())
        .await
        .map_err(|_| Error::Deadline)?
        .map_err(Error::from)
}

#[cfg(test)]
#[path = "earcon/voice_admission_tests.rs"]
mod tests;

#[cfg(test)]
pub(crate) use tests::{endpoint_fixture, timer_generation_fixture};

#[cfg(test)]
#[path = "controls/prompts/admission_tests.rs"]
mod prompt_tests;
