//! A queued wake may enter the run only after the owning reply settles.
use super::{Duration, Error, Future, Instant, Source, VoicePort};

pub enum WakeReply {
    None,
    Prompt(Option<crate::bridge_wake::LoopCapture>),
}

pub(super) fn at_boundary(source: &Source) -> bool {
    let controller = &source.controller;
    !source.muted
        && controller.has_played()
        && !source.stale()
        && !controller.barge_pending()
        && !controller.dispatch_waiting()
}

pub(super) async fn deliver(
    port: &mut impl VoicePort,
    source: &mut Source,
    cancelled: impl Future<Output = ()>,
) -> Result<bool, Error> {
    let ceiling = source.controller.run_ceiling().ok_or(Error::Deadline)?;
    let deadline = (Instant::now() + Duration::from_secs(5)).min(ceiling);
    let stopping = async {
        tokio::select! {
            () = cancelled => {},
            () = crate::bridge_endpoint::voice::ending() => {},
            () = crate::bridge_settings::settings_restart::requested() => {},
        }
    };
    match port.deliver_wake(deadline, stopping).await {
        Ok(WakeReply::None) => Ok(false),
        Ok(WakeReply::Prompt(capture)) => {
            source.resume_reply(false)?;
            source.loop_reply = capture;
            Ok(true)
        }
        Err(Error::Control) if crate::bridge_endpoint::voice::close_requested() => {
            source.controller.request_end();
            port.retire_audio();
            Ok(false)
        }
        Err(error) => Err(error),
    }
}
