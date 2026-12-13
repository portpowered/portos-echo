use super::Controller;
use crate::bridge_pacing::reply_lips::Lips;
use crate::bridge_screen::captions::{self, Mark};
use crate::faces::transcript;
use echo_core_api::{Command, Commands, Event, PacerCommand, PacerCommands, PacerEvent, PacerVoice, Subsystem};
use echo_sub_pacer::{LipStats, Pacer, State};
use std::{future::Future, sync::Arc, time::Duration};
use tokio::time::Instant;

tokio::task_local! {
    static CURRENT: (Arc<Controller>, Option<Lips>);
}

/// Bind the voice adapter and its optional screen sender to the runtime World.
pub async fn scope<F: Future>(world: Arc<Controller>, lips: Option<Lips>, work: F) -> F::Output {
    let delay = lips.as_ref().map(Lips::delay);
    dispatch(&world, &mut PacerEvent::ConfigureLips { delay });
    CURRENT.scope((world, lips), work).await
}

fn dispatch(world: &Controller, event: &mut PacerEvent) -> PacerCommands {
    let mut envelope = Event::Pacer(std::mem::replace(event, PacerEvent::Tick));
    let out = step(world, &mut world.state(), &mut envelope);
    if let Event::Pacer(recovered) = envelope {
        *event = recovered;
    }
    out
}

fn step(world: &Controller, state: &mut super::State, event: &mut Event) -> PacerCommands {
    let mut out = Commands::default();
    state.world.step(event, &mut out);
    world.check_step(state);
    out.take_pacer()
}

impl Controller {
    /// The reply voice effect from `[audio]`: off unless it raises the pitch.
    pub fn configure_voice(&self, audio: &echo_config::AudioConfig) {
        let voice = (audio.voice_pitch_semitones > 0).then_some(PacerVoice {
            semitones: audio.voice_pitch_semitones,
            formant_percent: audio.voice_formant_percent,
            presence_db: audio.voice_presence_db,
        });
        dispatch(self, &mut PacerEvent::ConfigureVoice(voice));
    }
}

pub(super) fn current_controller() -> Option<Arc<Controller>> {
    CURRENT.try_with(|(world, _)| world.clone()).ok()
}

pub struct PacerPort(Arc<Controller>);

impl PacerPort {
    /// Open on the scope's World, or on `standalone` outside one. The caller picks `standalone`, so its unit
    /// tests decide whether component fixtures get the voice fixture's floor: a feature here would also
    /// reach the caller's integration tests, which run the real World.
    #[must_use]
    pub fn open(lead_ms: u16, adaptive: bool, standalone: fn() -> Arc<Controller>) -> Self {
        let port = Self(current_controller().unwrap_or_else(standalone));
        port.send(PacerEvent::RunOpened { lead_ms, adaptive });
        port
    }

    pub fn dispatch(&self, event: &mut PacerEvent) -> PacerCommands {
        dispatch(&self.0, event)
    }

    pub fn send(&self, mut event: PacerEvent) -> PacerCommands {
        let mark = caption_mark(&event);
        let mut out = self.dispatch(&mut event);
        if matches!(out.notification(), Some(Command::Pacer(PacerCommand::LipBatch)))
            && let Some(batch) = out.take_lips()
        {
            let taken = CURRENT
                .try_with(|(_, lips)| lips.as_ref().is_some_and(|lips| lips.send(&batch)))
                .unwrap_or(false);
            self.dispatch(&mut PacerEvent::LipDelivered { taken });
        }
        if let Some(mark) = mark {
            let position = self.read(State::position);
            captions::mark(position, mark);
            transcript::mark(position, mark);
        }
        out
    }

    /// An assistant transcript piece, anchored to the reply audio received
    /// so far, for captions and for faces from her words.
    pub fn caption(&self, text: &str, done: bool) {
        let position = self.read(State::position);
        captions::piece(position, text, done);
        transcript::piece(position, text, done);
    }

    pub fn read<T>(&self, read: impl FnOnce(&State) -> T) -> T {
        read(&self.0.state().world.pacer.playback)
    }

    #[must_use]
    pub fn take_lip_stats(&self) -> LipStats {
        let mut state = self.0.state();
        let lip_stats = state.world.pacer.playback.lip_stats();
        step(&self.0, &mut state, &mut Event::Pacer(PacerEvent::LipStatsCollected));
        lip_stats
    }

    pub fn playout_due(&self) -> Option<Instant> {
        self.instant(self.read(Pacer::next_deadline))
    }

    #[must_use]
    pub fn mouth_change(&self) -> Option<bool> {
        let mut state = self.0.state();
        let mut out = Commands::default();
        state.world.tick_pacer(&mut out);
        if let Some(answer) = out.take_delegation() {
            state.delegation_answer = Some(answer);
        }
        self.0.check_step(&mut state);
        match out.take_pacer().notification() {
            Some(Command::Pacer(PacerCommand::MouthChanged(open))) => Some(open),
            _ => None,
        }
    }

    #[must_use]
    pub fn instant(&self, offset: Option<Duration>) -> Option<Instant> {
        offset.and_then(|offset| self.0.state().world.clock.start.checked_add(offset))
    }

    pub fn handed(&self) {
        let screen_wanted = CURRENT
            .try_with(|(_, lips)| lips.as_ref().and_then(Lips::wanted))
            .ok()
            .flatten();
        self.send(PacerEvent::FrameHanded { screen_wanted });
    }
}

/// What captions learn from a pacer input: hand-offs, discarded queues and reply ends.
fn caption_mark(event: &PacerEvent) -> Option<Mark> {
    use crate::bridge_screen::caption_strip::Reset;
    match event {
        PacerEvent::FrameHanded { .. } => Some(Mark::Handed),
        PacerEvent::Cut => Some(Mark::Reset(Reset::Cut)),
        PacerEvent::RemoteEnd | PacerEvent::RunOpened { .. } => Some(Mark::Reset(Reset::End)),
        PacerEvent::ReplySettled => Some(Mark::Settled),
        _ => None,
    }
}

impl Drop for PacerPort {
    fn drop(&mut self) {
        self.dispatch(&mut PacerEvent::RunClosed);
        let end = Mark::Reset(crate::bridge_screen::caption_strip::Reset::End);
        let position = self.read(State::position);
        captions::mark(position, end);
        transcript::mark(position, end);
    }
}
