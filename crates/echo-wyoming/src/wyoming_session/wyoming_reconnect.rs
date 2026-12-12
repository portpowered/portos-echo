use super::{Command, generation};
use crate::wyoming_events;
use crate::{ClientOptions, Error};
use echo_core_api::{Backoff, DeviceControl};
use std::{future::Future, sync::Arc};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{mpsc, watch},
    time::{sleep, timeout},
};

pub(crate) async fn connect<T, F, Fut>(opts: &ClientOptions, connector: &mut F, delayed: bool) -> T
where
    F: FnMut() -> Fut,
    Fut: Future<Output = std::io::Result<T>>,
{
    let mut backoff = Backoff::new(opts.reconnect_initial, opts.reconnect_cap);
    if delayed {
        sleep(backoff.next_delay()).await;
    }
    loop {
        if let Ok(Ok(socket)) = timeout(opts.connect_timeout, connector()).await {
            return socket;
        }
        sleep(backoff.next_delay()).await;
    }
}

pub(crate) struct Supervisor {
    pub(crate) opts: ClientOptions,
    pub(crate) commands: mpsc::Receiver<Command>,
    pub(crate) events: wyoming_events::Sender,
    pub(crate) end: watch::Sender<Option<Error>>,
    pub(crate) reset: watch::Receiver<u64>,
    pub(crate) control: Arc<dyn DeviceControl>,
}

impl Supervisor {
    pub(crate) async fn serve<T, F, Fut>(mut self, mut socket: T, mut connector: F)
    where
        T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
        F: FnMut() -> Fut,
        Fut: Future<Output = std::io::Result<T>>,
    {
        let mut enabled = None;
        loop {
            let (error, closing) = generation(
                socket,
                self.opts.clone(),
                &mut self.commands,
                self.events.clone(),
                &mut self.reset,
                &mut enabled,
                self.control.clone(),
            )
            .await;
            if closing || error == Error::Capacity {
                self.end.send_replace(Some(error));
                break;
            }
            // Never carry old generation commands/audio into another socket.
            while let Ok(command) = self.commands.try_recv() {
                if reject(Some(command)) {
                    self.end.send_replace(Some(Error::Closed));
                    return;
                }
            }
            let reconnect = connect(&self.opts, &mut connector, true);
            tokio::pin!(reconnect);
            socket = loop {
                tokio::select! {
                    socket = &mut reconnect => break socket,
                    command = self.commands.recv() => {
                        if reject(command) { self.end.send_replace(Some(Error::Closed)); return; }
                    }
                }
            };
        }
    }
}

fn reject(command: Option<Command>) -> bool {
    match command {
        Some(Command::Close(reply)) => {
            let _ = reply.send(Ok(()));
            return true;
        }
        Some(Command::Describe(reply)) => {
            let _ = reply.send(Err(Error::Disconnected));
        }
        Some(Command::Play(_, _, reply)) => {
            let _ = reply.send(Err(Error::Disconnected));
        }
        Some(Command::CutWithStats(reply)) => {
            let _ = reply.send(Err(Error::Disconnected));
        }
        #[cfg(test)]
        Some(Command::Cut(reply)) => {
            let _ = reply.send(Err(Error::Disconnected));
        }
        Some(
            Command::Register(_, reply)
            | Command::RemoteCapture(_, _, reply)
            | Command::EndRun(reply)
            | Command::Pause(reply)
            | Command::Thinking(_, reply)
            | Command::Speaker(_, _, reply)
            | Command::Error(_, _, reply),
        ) => {
            let _ = reply.send(Err(Error::Disconnected));
        }
        None => return true,
    }
    false
}

/// A generation that ended under the bridge, by fixed names only: the frame
/// whose handling failed (`unread` when the wire did, `none` without one), the
/// error's category, and whether a sent reply's `played` was still owed.
pub(super) fn drop_report(failed: Option<&'static str>, error: Error, played_lost: bool) -> echo_link::LinkDrop {
    let error = match error {
        Error::InvalidOptions => "invalid_options",
        Error::Disconnected => "transport",
        Error::Protocol => "protocol",
        Error::Capacity => "capacity",
        Error::Timeout => "timeout",
        Error::Busy => "busy",
        Error::Closed => "closed",
    };
    echo_link::LinkDrop {
        frame: failed.unwrap_or("none"),
        error,
        played_lost,
    }
}

#[cfg(test)]
#[path = "wyoming_reconnect_tests.rs"]
mod wyoming_tests;
