//! Open a remote start's call with its first text turn. The start, its deadlines and the turn moved
//! to `bridge_wake::admission::remote_start` (ADR 0056); their paths here keep working.
pub(crate) use crate::bridge_wake::admission::remote_start::*;
use crate::{Error, bridge_wake::admission::Voice};
use echo_contracts::endpoint::{AssistantState, Reply, StartSessionReply};
use tokio::time::Instant;

pub(crate) async fn open<R, W, P>(
    call: &mut crate::bridge_codex::MediaCall<'_, R, W, P>,
    options: &crate::bridge_codex::Options<'_>,
    tools: Vec<echo_codex::DynamicTool>,
    deadline: Instant,
) -> Result<(), Error>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
    P: echo_media::MediaPeer,
{
    let resuming = Voice::current().is_some_and(|voice| voice.park_opening());
    if let Some((text, speak)) = opening(resuming) {
        if speak {
            call.open_with_text(&text);
        } else {
            call.open_with_context(&text);
        }
    } else if resuming {
        let summary = crate::bridge_wake::park::armed_summary();
        if !summary.is_empty() {
            call.open_with_context(&format!("Still armed:\n{summary}"));
        }
    }
    call.start(options, tools, deadline)
        .await
        .inspect_err(|_| close_failed_timer_reply())?;
    admit_text(call).await
}

/// Acknowledge the opening text once the call has accepted it.
async fn admit_text<R, W, P>(call: &mut crate::bridge_codex::MediaCall<'_, R, W, P>) -> Result<(), Error>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
    P: echo_media::MediaPeer,
{
    let Some((turn, id, deadline)) = take_initial() else {
        if let Some(voice) = Voice::current() {
            crate::bridge_wake::park::resume(&voice, AssistantState::Listening)?;
        }
        return Ok(());
    };
    if turn.reply.is_closed() || Instant::now() >= deadline {
        return Err(Error::Deadline);
    }
    call.text_turn_opened().await?;
    if turn.reply.is_closed() || Instant::now() >= deadline {
        return Err(Error::Deadline);
    }
    let voice = Voice::current();
    let resuming = voice.as_ref().is_some_and(Voice::park_opening);
    let state = WakeStart::state(turn.wake.as_ref());
    if let Some(voice) = &voice {
        crate::bridge_wake::park::resume(voice, state)?;
    }
    if let Some(wake) = turn.wake {
        call.trace_wake_started(wake.origin, resuming.then_some(id.as_str()))?;
    }
    turn.reply
        .send(Reply::StartSession(StartSessionReply::admitted(&id, state)))
        .map_err(|_| Error::Control)?;
    if let Some(voice) = voice {
        voice.remote_admitted(&id);
    }
    Ok(())
}
