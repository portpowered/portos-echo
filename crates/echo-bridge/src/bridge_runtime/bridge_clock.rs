//! Explicit fake-time driver for guarded loopback runs only.
//!
//! `advance_playout {milliseconds: u64}` is the opt-in receipt contract.
//! Success emits `bridge.clock_advanced {milliseconds, epoch_ms, pcm, states}`.
//! PCM rows contain `epoch_ms/pcm_bytes/nonzero_samples/audible_samples` after
//! completed writes through the guarded local Wyoming forwarder. State rows
//! contain `epoch_ms/state` at projected publication; the step flushes the screen
//! snapshot before acknowledging. Epoch is paused Tokio time since owner startup.
//! An explicit `--sim-epoch` also anchors model-facing UTC to that clock.
//! Both pre-advance and post-advance drains require a voice-owner acknowledgement,
//! matching submitted/written PCM counts, and a screen publication receipt.
//! Missing/failed acknowledgements, overflow, a missing screen or a five-second
//! wall-clock watchdog expiry fail Control without a success receipt. This proves
//! bridge clock alignment, not socket delivery timing. Independent relay/SSE
//! observations corroborate bytes/order. Legacy `advance_clock` stays compatible.
//! After the last control (EOF) cleanup runs on resumed host time; scenario
//! deadlines such as a shown face's expiry stay pending and are reaped.
//! `muse_clock {unix_seconds: u64}` sets the Muse task clock, which moves only
//! on this control, and emits `bridge.muse_clock {unix_seconds, previous}`.
mod proxy;
pub(crate) use echo_bridge_world::clock_receipt as receipt;
#[cfg(test)]
#[path = "bridge_clock/tests.rs"]
mod receipt_tests;
use crate::bridge_endpoint::presence_fixture::{CAMERA, FakeCamera, Input as PresenceInput};
use crate::{Error, bridge_input::Settings, bridge_runtime::Control, bridge_trace::tick_fixture};
use serde_json::{Value, json};
use std::{
    future::Future,
    io::{Read, Write},
    time::{Duration, UNIX_EPOCH},
};
use tokio::sync::{mpsc, oneshot};

/// Run the normal bridge owner with an explicitly advanced Tokio clock.
/// # Errors
/// Rejects malformed controls, I/O failures and the normal runtime categories.
pub fn execute(settings: Settings) -> Result<(), Error> {
    if !settings.sim_clock || settings.model_url.is_none() {
        return Err(Error::Input);
    }
    let epoch = settings
        .sim_epoch
        .map(|seconds| UNIX_EPOCH.checked_add(Duration::from_secs(seconds)).ok_or(Error::Input))
        .transpose()?;
    let commands = input()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .map_err(|_| Error::Control)?;
    let muse = epoch.map_or_else(echo_svc_muse::ControlledClock::from_host, |time| {
        echo_svc_muse::ControlledClock::new(time.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs()))
    });
    runtime.block_on(async {
        let context = receipt::Context::new();
        let clock = epoch.map(|time| (time, tokio::time::Instant::now()));
        let work = receipt::CURRENT.scope(context.clone(), drive(Box::pin(run(settings, commands, context))));
        crate::bridge_time::SIM_TIME
            .scope(
                clock,
                crate::bridge_muse::SIM_CLOCK.scope(muse, CAMERA.scope(FakeCamera::new(), work)),
            )
            .await
    })
}

#[derive(Debug, PartialEq, Eq)]
struct Advance {
    milliseconds: u64,
    observed: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Advance(Advance),
    TraceWriter { held: bool },
    MuseClock { unix_seconds: u64 },
    PresenceCamera(PresenceInput),
}

async fn run(
    mut settings: Settings,
    commands: mpsc::Receiver<Result<Option<Action>, Error>>,
    context: receipt::Context,
) -> Result<(), Error> {
    let proxy = proxy::Proxy::bind(settings.wyoming.tcp_addr(), context.clone()).await?;
    settings.wyoming = proxy.address.into();
    let (stop, shutdown) = oneshot::channel();
    let (connector, world) = crate::bridge_world::connector(settings.wyoming.clone(), true)?;
    let work = async {
        let result = Box::pin(crate::bridge_voice::voice_entry::execute(
            settings,
            Control {
                utc_day: std::sync::Arc::new(|| 0),
                shutdown,
            },
            connector,
            Some(world.clone()),
        ))
        .await;
        result.and(world.publish())
    };
    tick_fixture::scope(
        world.has_witness(),
        control_loop(Box::pin(work), stop, commands, &context),
    )
    .await
}

async fn control_loop(
    work: impl Future<Output = Result<(), Error>>,
    stop: oneshot::Sender<bool>,
    mut commands: mpsc::Receiver<Result<Option<Action>, Error>>,
    context: &receipt::Context,
) -> Result<(), Error> {
    tokio::pin!(work);
    loop {
        tokio::select! {
            result = &mut work => return result,
            command = commands.recv() => match command {
                Some(Ok(Some(command))) => tokio::select! {
                    result = &mut work => return result,
                    result = apply_control(command, context) => result?,
                },
                Some(Ok(None)) => return finish(work, stop, Ok(()), context).await,
                Some(Err(error)) => return finish(work, stop, Err(error), context).await,
                None => return finish(work, stop, Err(Error::Control), context).await,
            }
        }
    }
}

async fn finish(
    work: impl Future<Output = Result<(), Error>>,
    stop: oneshot::Sender<bool>,
    control: Result<(), Error>,
    context: &receipt::Context,
) -> Result<(), Error> {
    // No more clock controls can arrive. The held driver prevents paused time
    // from auto-advancing, so teardown deadlines need real time.
    // Scenario deadlines (a shown face) end with scenario time, before it resumes.
    context.end();
    tokio::time::resume();
    let _ = stop.send(control.is_ok());
    let result = work.await;
    control.and(result)
}

/// Runs `future` with paused time moving only on explicit controls. While a
/// blocking task is in flight the current-thread runtime never auto-advances
/// paused time, so one held blocking task pins the clock and the runtime still
/// parks on its I/O and wakers, instead of a driver that is always ready and
/// keeps a core busy.
pub(crate) async fn drive<F: Future>(future: F) -> F::Output {
    let (release, released) = std::sync::mpsc::channel::<()>();
    let pin = tokio::task::spawn_blocking(move || {
        let _ = released.recv();
    });
    let output = future.await;
    drop(release);
    let _ = pin.await;
    output
}

async fn advance(milliseconds: u64) -> Result<(), Error> {
    let duration = Duration::from_millis(milliseconds);
    tokio::time::Instant::now()
        .checked_add(duration)
        .ok_or(Error::Control)?;
    tokio::time::advance(duration).await;
    emit(&json!({"event":"bridge.clock_advanced", "milliseconds":milliseconds}))
}

async fn advance_control(command: Advance, context: &receipt::Context) -> Result<(), Error> {
    if !command.observed {
        return advance(command.milliseconds).await;
    }
    let value = receipt::bounded(context.advance(command.milliseconds), Duration::from_secs(5)).await?;
    emit(&value)
}

async fn apply_control(command: Action, context: &receipt::Context) -> Result<(), Error> {
    match command {
        Action::Advance(command) => advance_control(command, context).await,
        Action::TraceWriter { held } => emit(&tick_fixture::control(held)?),
        Action::PresenceCamera(input) => {
            CAMERA
                .try_with(|camera| camera.apply(input))
                .map_err(|_| Error::Control)?
                .map_err(|_| Error::Control)?;
            emit(&json!({"event":"bridge.presence_camera_fixture","input":input}))
        }
        Action::MuseClock { unix_seconds } => {
            let previous = crate::bridge_muse::SIM_CLOCK
                .try_with(|clock| {
                    let previous = clock.seconds();
                    clock.set(unix_seconds);
                    previous
                })
                .map_err(|_| Error::Control)?;
            emit(&json!({"event":"bridge.muse_clock", "unix_seconds":unix_seconds, "previous":previous}))
        }
    }
}

fn emit(value: &Value) -> Result<(), Error> {
    writeln!(std::io::stdout(), "{value}")
        .and_then(|()| std::io::stdout().flush())
        .map_err(|_| Error::Control)
}

fn input() -> Result<mpsc::Receiver<Result<Option<Action>, Error>>, Error> {
    let (send, receive) = mpsc::channel(1);
    std::thread::Builder::new()
        .name("bridge-sim-control".into())
        .spawn(move || {
            let mut input = std::io::stdin().lock();
            loop {
                let command = line(&mut input).and_then(|line| line.map(|line| parse(&line)).transpose());
                let done = !matches!(command, Ok(Some(_)));
                if send.blocking_send(command).is_err() || done {
                    break;
                }
            }
        })
        .map_err(|_| Error::Control)?;
    Ok(receive)
}

fn line(input: &mut impl Read) -> Result<Option<Vec<u8>>, Error> {
    let mut bytes = Vec::new();
    loop {
        let mut byte = [0];
        match input.read(&mut byte).map_err(|_| Error::Control)? {
            0 if bytes.is_empty() => return Ok(None),
            0 => return Err(Error::Control),
            _ if byte[0] == b'\n' => return Ok(Some(bytes)),
            _ if bytes.len() >= 4096 => return Err(Error::Control),
            _ => bytes.push(byte[0]),
        }
    }
}

fn parse(bytes: &[u8]) -> Result<Action, Error> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| Error::Control)?;
    if value.as_object().is_none_or(|object| object.len() != 2) {
        return Err(Error::Control);
    }
    match value["action"].as_str() {
        Some("advance_clock" | "advance_playout") => Ok(Action::Advance(Advance {
            milliseconds: value["milliseconds"].as_u64().ok_or(Error::Control)?,
            observed: value["action"] == "advance_playout",
        })),
        Some("presence_camera_fixture") => Ok(Action::PresenceCamera(
            serde_json::from_value(value["input"].clone()).map_err(|_| Error::Control)?,
        )),
        Some("trace_writer_fixture") => Ok(Action::TraceWriter {
            held: value["held"].as_bool().ok_or(Error::Control)?,
        }),
        Some("muse_clock") => Ok(Action::MuseClock {
            unix_seconds: value["unix_seconds"].as_u64().ok_or(Error::Control)?,
        }),
        _ => Err(Error::Control),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presence_camera_fixture_validation() {
        assert_eq!(
            parse(br#"{"action":"presence_camera_fixture","input":"flat"}"#),
            Ok(Action::PresenceCamera(PresenceInput::Flat))
        );
        assert_eq!(
            parse(br#"{"action":"presence_camera_fixture","input":"unknown"}"#),
            Err(Error::Control)
        );
    }

    #[test]
    fn mcp_link_sim_clock_accepts_only_bounded_complete_unsigned_controls() {
        assert_eq!(
            parse(br#"{"action":"advance_clock","milliseconds":5000}"#),
            Ok(Action::Advance(Advance {
                milliseconds: 5000,
                observed: false
            }))
        );
        assert_eq!(
            parse(br#"{"action":"muse_clock","unix_seconds":110}"#),
            Ok(Action::MuseClock { unix_seconds: 110 })
        );
        for text in [
            r#"{"action":"muse_clock","unix_seconds":-1}"#,
            r#"{"action":"advance_clock","milliseconds":-1}"#,
            r#"{"action":"advance_clock","milliseconds":1.5}"#,
            r#"{"action":"unknown","milliseconds":0}"#,
            r#"{"action":"advance_clock","milliseconds":0,"extra":1}"#,
        ] {
            assert_eq!(parse(text.as_bytes()), Err(Error::Control));
        }
        assert_eq!(line(&mut &b""[..]), Ok(None));
        assert_eq!(line(&mut &b"partial"[..]), Err(Error::Control));
        assert_eq!(line(&mut &vec![b'x'; 4097][..]), Err(Error::Control));
    }
}
