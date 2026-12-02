use crate::{
    startup,
    transport::{Command, Transport},
};
use codex_app_server_client::{InProcessAppServerClient, InProcessServerEvent};
use echo_codex::{
    codex_io::{LocalFuture, LocalTransport},
    codex_rpc::RpcError,
    codex_supervisor::{LocalGeneration, LocalHome, LocalLauncher, SupervisorConfig},
};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::{Instant, interval_at},
};

/// Launch the prepared Codex facade in one independently owned generation.
pub struct Embedded;

impl LocalLauncher for Embedded {
    fn launch(&self, config: &SupervisorConfig, home: LocalHome) -> Box<dyn LocalGeneration> {
        let (stop, stop_rx) = oneshot::channel();
        let (ready_tx, ready) = oneshot::channel();
        let overrides = config.config_overrides.clone();
        let capacity = config.max_notifications;
        let pending = config.max_pending_requests;
        let deadline = config.request_timeout;
        let worker = tokio::spawn(async move {
            let Ok(client) = startup::start(&home, overrides, capacity).await else {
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
                if matches!(event, InProcessServerEvent::Lagged { .. }) {
                    break RpcError::EventsFull;
                }
                match events.try_reserve() {
                    Ok(permit) => {
                        sample.high_water = sample.high_water.max(events.max_capacity() - events.capacity());
                        permit.send(event);
                    }
                    Err(mpsc::error::TrySendError::Full(())) => {
                        sample.high_water = events.max_capacity();
                        break RpcError::EventsFull;
                    }
                    Err(mpsc::error::TrySendError::Closed(())) => break RpcError::Disconnected,
                }
            }
        }
    };
    sample.trace();
    tracing::debug!(generation = sample.id, ?reason, "Codex embedded generation retired");
    reason
}

struct DrainSample {
    id: u64,
    start: Instant,
    drained: u32,
    high_water: usize,
}

impl DrainSample {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            start: Instant::now(),
            drained: 0,
            high_water: 0,
        }
    }

    fn trace(&mut self) {
        let seconds = self.start.elapsed().as_secs_f64();
        if seconds > 0.0 {
            tracing::debug!(
                generation = self.id,
                drained_events_per_second = f64::from(self.drained) / seconds,
                queue_high_water = self.high_water,
                "Codex embedded event drain"
            );
        }
        self.start = Instant::now();
        self.drained = 0;
    }
}
