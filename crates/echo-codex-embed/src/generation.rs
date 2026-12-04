use crate::{
    startup,
    transport::{Command, Transport},
};
use codex_app_server_client::{InProcessAppServerClient, InProcessServerEvent};
use echo_codex::{
    codex_io::{LocalFuture, LocalTransport},
    codex_rpc::RpcError,
    codex_supervisor::{ExecEnvironment, LocalGeneration, LocalHome, LocalLauncher, SupervisorConfig},
};
use echo_contracts::secret::Secret;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::{Instant, interval_at},
};
use tracing_subscriber::{EnvFilter, Layer, filter::FilterExt, prelude::*};

/// Launch the prepared Codex facade in one independently owned generation.
pub struct Embedded;

impl LocalLauncher for Embedded {
    fn launch(&self, config: &SupervisorConfig, home: LocalHome) -> Box<dyn LocalGeneration> {
        let (stop, stop_rx) = oneshot::channel();
        let (ready_tx, ready) = oneshot::channel();
        let overrides = config.config_overrides.clone();
        let exec = config.exec_environment.as_ref().map(|exec| ExecEnvironment {
            url: exec.url.clone(),
            bearer: Secret::new(exec.bearer.expose().clone()),
        });
        let capacity = config.max_notifications;
        let pending = config.max_pending_requests;
        let deadline = config.request_timeout;
        let worker = tokio::spawn(async move {
            let Ok(client) = Box::pin(startup::start(home.path(), &home.cwd(), (overrides, exec), capacity)).await
            else {
                return Err(RpcError::Disconnected);
            };
            let (events, events_rx) = mpsc::channel(capacity);
            let (commands, commands_rx) = mpsc::channel(1);
            let (retired, retired_rx) = watch::channel(None);
            let io = Transport::new(
                client.request_handle(),
                events_rx,
                commands,
                retired_rx,
                pending,
                deadline,
            );
            if ready_tx.send(io).is_err() {
                return client.shutdown().await.map_err(|_| RpcError::Disconnected);
            }
            serve(client, events, commands_rx, retired, stop_rx, deadline).await
        });
        Box::new(Generation {
            stop: Some(stop),
            ready,
            worker,
        })
    }
}

struct Generation {
    stop: Option<oneshot::Sender<()>>,
    ready: oneshot::Receiver<Transport>,
    worker: JoinHandle<Result<(), RpcError>>,
}

impl LocalGeneration for Generation {
    fn ready(&mut self) -> LocalFuture<'_, Box<dyn LocalTransport>> {
        Box::pin(async {
            let io = (&mut self.ready).await.map_err(|_| RpcError::Disconnected)?;
            Ok(Box::new(io) as Box<dyn LocalTransport>)
        })
    }

    fn shutdown(&mut self) -> LocalFuture<'_, ()> {
        Box::pin(async {
            if let Some(stop) = self.stop.take() {
                let _ = stop.send(());
            }
            (&mut self.worker).await.map_err(|_| RpcError::Disconnected)?
        })
    }
}

async fn serve(
    mut client: InProcessAppServerClient,
    events: mpsc::Sender<InProcessServerEvent>,
    mut commands: mpsc::Receiver<Command>,
    retired: watch::Sender<Option<RpcError>>,
    mut stop: oneshot::Receiver<()>,
    deadline: Duration,
) -> Result<(), RpcError> {
    let reason = drain(&mut client, &events, &mut commands, &mut stop, deadline).await;
    retired.send_replace(Some(reason));
    client.shutdown().await.map_err(|_| RpcError::Disconnected)
}

async fn drain(
    client: &mut InProcessAppServerClient,
    events: &mpsc::Sender<InProcessServerEvent>,
    commands: &mut mpsc::Receiver<Command>,
    stop: &mut oneshot::Receiver<()>,
    deadline: Duration,
) -> RpcError {
    let mut sample = DrainSample::new();
    let second = Duration::from_secs(1);
    let mut interval = interval_at(sample.start + second, second);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let reason = loop {
        tokio::select! {
            biased;
            _ = &mut *stop => break RpcError::Disconnected,
            _ = interval.tick() => sample.trace(),
            command = commands.recv() => {
                let Some(command) = command else {
                    break RpcError::Disconnected;
                };
                tokio::select! {
                    _ = &mut *stop => break RpcError::Disconnected,
                    result = tokio::time::timeout(deadline, command.apply(client)) => {
                        if result.is_err() {
                            break RpcError::Deadline;
                        }
                    }
                }
            }
            event = client.next_event() => {
                let Some(event) = event else {
                    break RpcError::Disconnected;
                };
                sample.drained += 1;
                if let Err(reason) = sample.enqueue(events, event) {
                    break reason;
                }
            }
        }
    };
    sample.trace();
    tracing::dispatcher::with_default(&sample.telemetry, || {
        tracing::debug!(generation = sample.id, ?reason, "Codex embedded generation retired");
    });
    reason
}

struct DrainSample {
    id: u64,
    start: Instant,
    drained: u32,
    high_water: usize,
    telemetry: tracing::Dispatch,
}

impl DrainSample {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            start: Instant::now(),
            drained: 0,
            high_water: 0,
            telemetry: telemetry_dispatch(),
        }
    }

    fn enqueue(
        &mut self,
        events: &mpsc::Sender<InProcessServerEvent>,
        event: InProcessServerEvent,
    ) -> Result<(), RpcError> {
        if matches!(event, InProcessServerEvent::Lagged { .. }) {
            return Err(RpcError::EventsFull);
        }
        match events.try_reserve() {
            Ok(permit) => {
                self.high_water = self.high_water.max(events.max_capacity() - events.capacity());
                permit.send(event);
                Ok(())
            }
            Err(mpsc::error::TrySendError::Full(())) => {
                self.high_water = events.max_capacity();
                Err(RpcError::EventsFull)
            }
            Err(mpsc::error::TrySendError::Closed(())) => Err(RpcError::Disconnected),
        }
    }

    fn trace(&mut self) {
        let seconds = self.start.elapsed().as_secs_f64();
        if seconds > 0.0 {
            tracing::dispatcher::with_default(&self.telemetry, || {
                tracing::debug!(
                    generation = self.id,
                    drained_events_per_second = f64::from(self.drained) / seconds,
                    queue_high_water = self.high_water,
                    "Codex embedded event drain"
                );
            });
        }
        self.start = Instant::now();
        self.drained = 0;
    }
}

fn telemetry_dispatch() -> tracing::Dispatch {
    let requested = EnvFilter::from_default_env();
    let generation = tracing_subscriber::filter::filter_fn(|metadata| metadata.target() == module_path!());
    let output = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_filter(generation.and(requested));
    tracing::Dispatch::new(tracing_subscriber::registry().with(output))
}

#[cfg(test)]
mod tests {
    use super::*;
    use codex_app_server_protocol::{ConfigWarningNotification, ServerNotification};

    #[test]
    fn event_queue_full_retires_with_the_generation_high_water_mark() -> Result<(), Box<dyn std::error::Error>> {
        let (send, mut receive) = mpsc::channel(1);
        let mut sample = DrainSample::new();
        let warning = |summary: &str| {
            InProcessServerEvent::ServerNotification(Box::new(ServerNotification::ConfigWarning(
                ConfigWarningNotification {
                    summary: summary.into(),
                    details: None,
                    path: None,
                    range: None,
                },
            )))
        };
        assert_eq!(sample.enqueue(&send, warning("accepted")), Ok(()));
        assert_eq!(sample.enqueue(&send, warning("overflow")), Err(RpcError::EventsFull));
        assert_eq!(sample.high_water, 1);
        let accepted = receive.try_recv()?;
        let InProcessServerEvent::ServerNotification(note) = accepted else {
            return Err("expected a notification".into());
        };
        assert!(matches!(*note, ServerNotification::ConfigWarning(warning) if warning.summary == "accepted"));
        assert!(matches!(receive.try_recv(), Err(mpsc::error::TryRecvError::Empty)));
        let next = DrainSample::new();
        assert_ne!(next.id, sample.id);
        assert_eq!((next.drained, next.high_water), (0, 0));
        Ok(())
    }
}
