//! Deliver one wake using the active call's native text and speech operations.
use super::{Call, Error};
use crate::bridge_wake::{Wake, wake_text};
use echo_config::LiveProtocol;
use echo_media::{EventChannel, MediaPeer};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::Instant,
};

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Call<'_, R, W> {
    pub(super) async fn realtime_text(
        &mut self,
        events: &dyn EventChannel,
        text: &str,
        speak: bool,
    ) -> Result<(), Error> {
        let item = json!({"type":"conversation.item.create","item":{"type":"message","role":"user",
            "content":[{"type":"input_text","text":text}]}});
        send(events, item).await?;
        self.note_turn(
            "call.text_sent",
            json!({"chars":text.chars().count(),"via":"data_channel"}),
        )?;
        if speak {
            send(events, json!({"type":"response.create"})).await?;
            self.note_turn("call.response_requested", json!({"via":"data_channel"}))?;
        }
        Ok(())
    }

    pub(super) async fn append_wake(
        &mut self,
        wake: &Wake,
        deadline: Instant,
        cancelled: impl Future<Output = ()>,
    ) -> Result<(), Error> {
        tokio::pin!(cancelled);
        self.append_text("user", &wake_text(wake), deadline, cancelled.as_mut())
            .await?;
        if wake.speak {
            let params = json!({"threadId":self.thread,"text":wake.text});
            self.append_request("thread/realtime/appendSpeech", params, deadline, cancelled.as_mut())
                .await?;
            self.wake_heard()?;
            self.wake_spoken(&wake.text);
        }
        Ok(())
    }
}

async fn send(events: &dyn EventChannel, message: Value) -> Result<(), Error> {
    match events.send_event(message.to_string()).await {
        Ok(true) => Ok(()),
        _ => Err(Error::Unavailable),
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: MediaPeer> super::super::MediaCall<'_, R, W, P> {
    pub(crate) async fn send_wake(
        &mut self,
        wake: &Wake,
        deadline: Instant,
        cancelled: impl Future<Output = ()>,
    ) -> Result<(), Error> {
        match self.protocol() {
            LiveProtocol::Live | LiveProtocol::LiveApi => {
                return self.call.append_wake(wake, deadline, cancelled).await;
            }
            LiveProtocol::Realtime => {}
        }
        let events = self.events().ok_or(Error::Unavailable)?;
        let text = wake_text(wake);
        tokio::select! {
            biased;
            () = cancelled => Err(Error::Control),
            result = tokio::time::timeout_at(deadline, self.call.realtime_text(events.as_ref(), &text, wake.speak)) =>
                result.map_err(|_| Error::Deadline)?,
        }
    }
}
