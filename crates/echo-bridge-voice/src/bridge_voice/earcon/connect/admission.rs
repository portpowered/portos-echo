//! Local and remote wake arbitration while the authenticated speaker is idle.
use super::{Admission, DeviceRun, Gate, ServeNotice, Voice, idle_message, remote_admission, wait};
use crate::{Error, bridge_codex, bridge_voice::connection};
use echo_codex::codex_io::RpcIo;
use echo_link::EchoLink;
use std::future::Future;
use tokio::io::{AsyncRead, AsyncWrite};

pub(super) async fn select_admission<L: EchoLink, R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    client: &L,
    events: &mut L::Events,
    io: &mut RpcIo<R, W>,
    policy: (&mut bool, &mut Gate<'_>),
    remote: Option<(&Voice, &remote_admission::Options<DeviceRun<L>>)>,
    cancelled: impl Future<Output = ()>,
    observe: &mut impl FnMut(ServeNotice) -> Result<(), Error>,
) -> Result<Option<Admission<DeviceRun<L>>>, Error> {
    let (muted, gate) = policy;
    tokio::pin!(cancelled);
    loop {
        let start = tokio::select! {
            biased;
            result = wait(client, events, io, (muted, gate), cancelled.as_mut(), observe) => {
                let wake = result?;
                if wake.is_some() { connection::settle(events, muted, observe).await?; }
                if wake.is_some() && *muted { continue; }
                if wake.is_some()
                    && let Some((voice, _)) = remote
                    && voice.has_park()
                    && voice.claim_park(None, crate::bridge_wake::park::By::WakeWord).is_none()
                {
                    client.end_run().await?;
                    continue;
                }
                return Ok(wake.map(Admission::wake));
            }
            start = remote_admission::next(remote.map(|(endpoint, _)| endpoint), remote.is_some()) => start,
        };
        connection::settle(events, muted, observe).await?;
        if let Some(remote) = remote {
            let admission = tokio::select! {
                biased;
                () = cancelled.as_mut() => return Err(Error::Control),
                result = idle_control(io) => return result.map(|()| None),
                result = remote_admission::prepare((client, events), (remote.0, start), remote.1, (muted, gate), observe) => result?,
            };
            if admission.is_some() {
                return Ok(admission);
            }
        }
    }
}

async fn idle_control<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(io: &mut RpcIo<R, W>) -> Result<(), Error> {
    loop {
        let event = io.next_event().await.map_err(bridge_codex::rpc_error)?;
        idle_message(io, event)?;
        tokio::task::yield_now().await;
    }
}
