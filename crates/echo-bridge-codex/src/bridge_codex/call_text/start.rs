//! How a call starts: the camera view's hold on a text start's reply request
//! (`bridge_vision`), and a remote start's opening text (`bridge_wake::admission::remote_start`).
//! Both read the call, so they live with it, above the view and the admission.
use super::super::{MediaCall, Options};
use crate::{
    Error,
    bridge_camera::OwnCamera,
    bridge_trace::Trace,
    bridge_vision::{
        Vision,
        uplink::{self, CallMedia},
    },
    bridge_wake::{
        admission::{
            Voice,
            remote_start::{WakeStart, close_failed_timer_reply, opening, take_initial},
        },
        park,
    },
};
use echo_config::LiveProtocol;
use echo_contracts::endpoint::{AssistantState, Reply, StartSessionReply};
use echo_media::MediaPeer;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::Instant,
};

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: MediaPeer> MediaCall<'_, R, W, P> {
    /// Before the call starts: with a camera view, a realtime text start's
    /// reply request waits for its first frame, and each hand-off carries its newest.
    pub fn prepare_vision(&mut self, own: Option<&OwnCamera>) {
        let (viewed, image) = crate::bridge_vision::prepare(own);
        self.hold_text_reply(viewed);
        self.handoff_image(image.as_deref());
    }

    /// Start the call's camera view when the camera may stream into it: images
    /// that take the held reply request, or a Live API call's video.
    pub async fn start_vision(&mut self, own: Option<&OwnCamera>, trace: Option<Trace>) -> Option<Vision> {
        match self.protocol() {
            LiveProtocol::Live | LiveProtocol::Realtime => {
                let reply = self.held_reply();
                crate::bridge_vision::start(own, self.events(), reply, trace).await
            }
            LiveProtocol::LiveApi => {
                let media = self.camera_media();
                self.realtime.rewire(media);
                uplink::start(own, self.realtime.camera(), trace)
            }
        }
    }

    /// The current peer's parts a Live API call's camera view sends on.
    pub(in crate::bridge_codex) fn camera_media(&self) -> CallMedia {
        CallMedia {
            video: self.peer.video(),
            events: self.peer.events(),
        }
    }

    /// Open a remote start's call with its first text turn, then start it.
    /// # Errors
    /// As [`MediaCall::start`].
    pub async fn start_with_opening(
        &mut self,
        options: &Options<'_>,
        tools: Vec<echo_codex::DynamicTool>,
        deadline: Instant,
    ) -> Result<(), Error> {
        let resuming = Voice::current().is_some_and(|voice| voice.park_opening());
        if let Some((text, speak)) = opening(resuming) {
            if speak {
                self.open_with_text(&text);
            } else {
                self.open_with_context(&text);
            }
        } else if resuming {
            let summary = park::armed_summary();
            if !summary.is_empty() {
                self.open_with_context(&format!("Still armed:\n{summary}"));
            }
        }
        self.start(options, tools, deadline)
            .await
            .inspect_err(|_| close_failed_timer_reply())?;
        self.admit_text().await
    }

    /// Acknowledge the opening text once the call has accepted it.
    async fn admit_text(&mut self) -> Result<(), Error> {
        let Some((turn, id, deadline)) = take_initial() else {
            if let Some(voice) = Voice::current() {
                park::resume(&voice, AssistantState::Listening)?;
            }
            return Ok(());
        };
        if turn.reply.is_closed() || Instant::now() >= deadline {
            return Err(Error::Deadline);
        }
        self.text_turn_opened().await?;
        if turn.reply.is_closed() || Instant::now() >= deadline {
            return Err(Error::Deadline);
        }
        let voice = Voice::current();
        let resuming = voice.as_ref().is_some_and(Voice::park_opening);
        let state = WakeStart::state(turn.wake.as_ref());
        if let Some(voice) = &voice {
            park::resume(voice, state)?;
        }
        if let Some(wake) = turn.wake {
            self.trace_wake_started(wake.origin, resuming.then_some(id.as_str()))?;
        }
        turn.reply
            .send(Reply::StartSession(StartSessionReply::admitted(&id, state)))
            .map_err(|_| Error::Control)?;
        if let Some(voice) = voice {
            voice.remote_admitted(&id);
        }
        Ok(())
    }
}
