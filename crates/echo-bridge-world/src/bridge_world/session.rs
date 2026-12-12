use super::{Controller, State, call, pacer};
use crate::Error;
#[cfg(test)]
use echo_core_api::SessionTimer;
use echo_core_api::{
    CallCommands, CallEvent, Commands, Event, FollowUp, SessionChange, SessionCommand, SessionCommands, SessionError,
    SessionEvent, SessionHandle, SessionOutcome, SessionToolAction, SessionToolDecision, SessionToolEvent, SessionView,
    UplinkEvent,
};
use std::{fmt, future::Future, sync::Arc, time::Duration};
use tokio::time::Instant;

mod park;
mod turn;
mod view;

/// The service's lease on the active run. The slot is released on all exits,
/// including cancellation and a failed playback or device acknowledgement.
pub struct SessionPort {
    world: Arc<Controller>,
    handle: SessionHandle,
    token: Arc<()>,
}

impl fmt::Debug for SessionPort {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.world.state().world.pacer.session, formatter)
    }
}

impl Controller {
    fn session_step(&self, state: &mut State, event: SessionEvent) -> SessionCommands {
        self.session_envelope(state, &mut Event::Session(event))
    }

    fn session_envelope(&self, state: &mut State, event: &mut Event) -> SessionCommands {
        let mut out = Commands::default();
        state.world.step(event, &mut out);
        self.check_step(state);
        out.take_session()
    }

    fn admit(
        self: Arc<Self>,
        opened: Instant,
        listen: Option<Duration>,
        max: Duration,
        response_due: Instant,
        reuse_call: bool,
    ) -> Result<SessionPort, Error> {
        let mut state = self.state();
        let token = Arc::new(());
        let (index, generation) = state.runs.insert(token.clone()).ok_or(Error::Control)?;
        let session = SessionHandle { index, generation };
        let event = SessionEvent::Wake {
            session,
            opened: opened.into_std(),
            listen,
            max,
            response_due: response_due.into_std(),
            reuse_call,
        };
        let result = self.session_step(&mut state, event);
        if result.effects
            != [
                Some(SessionCommand::StartCapture { session }),
                (!reuse_call).then_some(SessionCommand::OpenCall { session }),
            ]
        {
            state.runs.remove(index, generation);
            return Err(session_error(result.outcome));
        }
        call::step(
            &self,
            &mut state,
            CallEvent::Uplink {
                run: session,
                event: UplinkEvent::CaptureOpened,
            },
        );
        drop(state);
        Ok(SessionPort {
            world: self,
            handle: session,
            token,
        })
    }

    pub fn loop_session(&self, token: &Arc<()>) -> Option<SessionHandle> {
        let state = self.state();
        let owner = &state.world.pacer.session;
        let view = owner.view();
        let session = view.session?;
        let matches = state
            .runs
            .get(session.index, session.generation)
            .is_some_and(|current| Arc::ptr_eq(current, token));
        (matches && !view.closing && !owner.ending()).then_some(session)
    }

    pub fn set_loop_hold(&self, session: SessionHandle, until: Option<Instant>) -> bool {
        let mut state = self.state();
        let now = Instant::now();
        let until = until.map(|deadline| deadline.saturating_duration_since(now));
        let result = self.session_step(&mut state, SessionEvent::LoopHold { session, until });
        self.tick_needed.notify_one();
        self.loop_hold_changed.send_replace(());
        result.outcome == Some(Ok(SessionOutcome::Applied))
    }

    #[cfg(any(test, feature = "fake"))]
    fn admit_fixture(self: Arc<Self>, opened: Instant, max: Option<Duration>) -> Result<SessionPort, Error> {
        self.admit(opened, None, max.unwrap_or(Duration::from_secs(600)), opened, true)
    }
}

/// Admit the run before opening its call. The voice loop replaces this initial
/// response deadline once negotiation has completed.
/// # Errors
/// `Error::Deadline` when the response deadline overflows; the admission's refusal or `work`'s own error.
pub async fn open_call(
    opened: Instant,
    listen: Option<Duration>,
    max: Duration,
    response_timeout: Duration,
    work: impl Future<Output = Result<(), Error>>,
) -> Result<SessionPort, Error> {
    let response_due = opened.checked_add(response_timeout).ok_or(Error::Deadline)?;
    let run =
        pacer::current_controller()
            .unwrap_or_else(Controller::new)
            .admit(opened, listen, max, response_due, false)?;
    work.await?;
    run.apply_event(SessionEvent::CallOpened { session: run.handle })?;
    Ok(run)
}

/// # Errors
/// The World holds no call to close, or `work`'s own error.
pub async fn close_call(work: impl Future<Output = Result<(), Error>>) -> Result<(), Error> {
    let world = pacer::current_controller().unwrap_or_else(Controller::new);
    let out = world.session_step(&mut world.state(), SessionEvent::CallCloseDue);
    if out.effects[0] != Some(SessionCommand::CloseCall) {
        return Err(session_error(out.outcome));
    }
    work.await
}

impl SessionPort {
    /// # Errors
    /// The World's refusal of the event, as the session reducer reports it, or a poisoned World.
    #[cfg(any(test, feature = "fake"))]
    pub fn open(opened: Instant, max: Option<Duration>) -> Result<Self, Error> {
        pacer::current_controller()
            .unwrap_or_else(Controller::new)
            .admit_fixture(opened, max)
    }

    /// # Errors
    /// The World's refusal of the event, as the session reducer reports it, or a poisoned World.
    pub fn on_connected_call(
        opened: Instant,
        listen: Option<Duration>,
        max: Duration,
        response_due: Instant,
    ) -> Result<Self, Error> {
        pacer::current_controller()
            .unwrap_or_else(Controller::new)
            .admit(opened, listen, max, response_due, true)
    }

    fn dispatch(&self, change: SessionChange) -> SessionCommands {
        self.send(SessionEvent::Run {
            session: self.handle,
            change,
        })
    }

    fn send(&self, event: SessionEvent) -> SessionCommands {
        let mut state = self.world.state();
        let session = self.handle;
        if state.runs.get(session.index, session.generation).is_none() {
            return SessionCommands::default();
        }
        self.world.session_step(&mut state, event)
    }

    fn apply(&self, change: SessionChange) -> Result<(), Error> {
        self.apply_event(SessionEvent::Run {
            session: self.handle,
            change,
        })
    }

    fn apply_event(&self, event: SessionEvent) -> Result<(), Error> {
        match self.send(event).outcome {
            Some(Ok(SessionOutcome::Applied)) => Ok(()),
            outcome => Err(session_error(outcome)),
        }
    }

    fn read<T>(&self, read: impl FnOnce(&echo_sub_session::State) -> T) -> T {
        read(&self.world.state().world.pacer.session)
    }

    fn view(&self) -> SessionView {
        self.read(echo_sub_session::State::view)
    }

    #[must_use]
    pub fn token(&self) -> &Arc<()> {
        &self.token
    }

    #[must_use]
    pub fn uplink(&self, event: UplinkEvent<'_>) -> CallCommands {
        call::step(
            &self.world,
            &mut self.world.state(),
            CallEvent::Uplink {
                run: self.handle,
                event,
            },
        )
    }

    #[must_use]
    pub fn uplink_pending(&self) -> bool {
        let view = self.world.state().world.pacer.call.view();
        view.uplink_run == Some(self.handle) && view.backlog_depth != 0
    }

    /// # Errors
    /// The World's refusal of the event, as the session reducer reports it, or a poisoned World.
    pub fn answer_tool(&self, key: String, action: SessionToolAction) -> Result<(SessionToolDecision, bool), Error> {
        let mut state = self.world.state();
        let session = self.handle;
        if state.runs.get(session.index, session.generation).is_none() {
            return Err(Error::Control);
        }
        if let Some(cached) = state.tools.replay(&key) {
            return Ok((cached, true));
        }
        let tool = state.tools.start(key).ok_or(Error::Control)?;
        let start = SessionEvent::Tool(SessionToolEvent::Started { session, tool, action });
        let mut commands = self.world.session_step(&mut state, start);
        let Some(SessionCommand::Tool(decision)) = commands.take_effect() else {
            state.tools.remove(tool);
            return Err(session_error(commands.outcome));
        };
        let end = SessionEvent::Tool(SessionToolEvent::Ended { session, tool });
        let outcome = self.world.session_step(&mut state, end).outcome;
        if outcome != Some(Ok(SessionOutcome::Applied)) {
            state.tools.remove(tool);
            return Err(session_error(outcome));
        }
        state.tools.retain(tool, decision).ok_or(Error::Control)?;
        Ok((decision, false))
    }

    /// # Errors
    /// The World's refusal of the event, as the session reducer reports it, or a poisoned World.
    pub fn configure_tools(&self, listen: Option<Duration>, max: Duration) -> Result<(), Error> {
        self.apply(SessionChange::ConfigureTools { listen, max })
    }

    pub fn ending(&self) -> bool {
        self.read(echo_sub_session::State::ending)
    }

    pub fn request_end(&self) {
        self.send(SessionEvent::ExplicitEnd { session: self.handle });
    }

    #[cfg(any(test, feature = "fake"))]
    pub fn granted(&self) -> Option<Instant> {
        self.read(echo_sub_session::State::granted).map(Instant::from_std)
    }

    #[cfg(any(test, feature = "fake"))]
    #[must_use]
    pub fn answered_count(&self) -> usize {
        self.world.state().tools.len()
    }

    pub fn idle_deadline(&self) -> Option<Instant> {
        self.view().idle_deadline.map(Instant::from_std)
    }

    pub fn run_ceiling(&self) -> Option<Instant> {
        self.read(echo_sub_session::State::run_ceiling).map(Instant::from_std)
    }

    pub fn loop_hold(&self) -> Option<Instant> {
        self.read(echo_sub_session::State::loop_hold).map(Instant::from_std)
    }

    #[must_use]
    pub fn loop_hold_changed(&self) -> tokio::sync::watch::Receiver<()> {
        self.world.loop_hold_changed.subscribe()
    }

    #[must_use]
    pub fn playback_timeout(&self, now: Instant, grace: Duration) -> echo_link::PlaybackTimeout {
        let (world, session) = (self.world.clone(), self.handle);
        let mut changed = self.loop_hold_changed();
        let initial = self.run_ceiling().unwrap_or(now);
        echo_link::PlaybackTimeout::Managed(Box::pin(async move {
            let mut ceiling = Instant::now()
                .checked_add(initial.saturating_duration_since(now))
                .unwrap_or(initial);
            loop {
                let hold = {
                    let state = world.state();
                    let owner = &state.world.pacer.session;
                    owner.loop_hold().filter(|_| owner.view().session == Some(session))
                };
                // Releasing the hold restores the session waits. Leave this transport
                // guard enough time for those waits to settle or cut the active Play.
                if let Some(hold) = hold.map(Instant::from_std) {
                    ceiling = ceiling.max(hold);
                }
                let remaining = ceiling
                    .checked_add(grace)
                    .map_or(Duration::MAX, |due| due.saturating_duration_since(Instant::now()));
                tokio::select! {
                    biased;
                    _ = changed.changed() => {},
                    () = tokio::time::sleep(remaining) => return,
                }
            }
        }))
    }

    pub fn follow_up(&self) -> FollowUp {
        self.read(echo_sub_session::State::follow_up)
    }

    #[cfg(test)]
    fn deadline_reached(&self, timer: SessionTimer) -> bool {
        self.send(SessionEvent::Deadline {
            session: self.handle,
            timer,
        })
        .outcome
            == Some(Ok(SessionOutcome::DeadlineReached(true)))
    }

    pub fn set_response_due(&self, due: Instant) {
        self.dispatch(SessionChange::ResponseDue(due.into_std()));
    }

    /// # Errors
    /// The World's refusal of the event, as the session reducer reports it, or a poisoned World.
    pub fn admit_response(&self, due: Instant) -> Result<(), Error> {
        self.apply(SessionChange::AdmitResponse(due.into_std()))
    }

    /// # Errors
    /// The World's refusal of the event, as the session reducer reports it, or a poisoned World.
    pub fn replacement_deadline(&self) -> Result<Instant, Error> {
        self.read(|state| state.replacement_deadline(Instant::now().into_std()))
            .map(Instant::from_std)
            .map_err(map_error)
    }

    pub fn reply_settled(&self) {
        self.send(SessionEvent::ReplySettled { session: self.handle });
    }

    /// # Errors
    /// The World's refusal of the event, as the session reducer reports it, or a poisoned World.
    pub fn listen_after_reply(&self, timeout: Duration) -> Result<(), Error> {
        self.apply(SessionChange::Listen(timeout))
    }

    /// # Errors
    /// The World's refusal of the event, as the session reducer reports it, or a poisoned World.
    pub fn resume(&self, preserve_dispatch: bool) -> Result<(), Error> {
        self.apply(SessionChange::Resume { preserve_dispatch })
    }

    pub fn renew_idle(&self) {
        self.dispatch(SessionChange::RenewIdle);
    }

    /// # Errors
    /// The World's refusal of the event, as the session reducer reports it, or a poisoned World.
    pub fn begin_close(&self, mouth_drained: bool) -> Result<(), Error> {
        let commands = self.dispatch(SessionChange::BeginClose { mouth_drained });
        if commands.effects[0] == Some(SessionCommand::EndSession { session: self.handle }) {
            Ok(())
        } else {
            Err(session_error(commands.outcome))
        }
    }

    /// # Errors
    /// The World's refusal of the event, as the session reducer reports it, or a poisoned World.
    pub fn finish_close(&self, mouth_drained: bool) -> Result<(), Error> {
        self.apply(SessionChange::FinishClose { mouth_drained })
    }

    /// # Errors
    /// The World's refusal of the event, as the session reducer reports it, or a poisoned World.
    pub fn played(&self, stopped: bool) -> Result<bool, Error> {
        match self
            .send(SessionEvent::ReplyPlayed {
                session: self.handle,
                output_stopped: stopped,
            })
            .outcome
        {
            Some(Ok(SessionOutcome::Played(played))) => Ok(played),
            outcome => Err(session_error(outcome)),
        }
    }

    pub fn microphone_started(&self) {
        self.dispatch(SessionChange::CaptureStarted);
    }

    pub fn microphone_ended(&self) {
        self.send(SessionEvent::CaptureEnded { session: self.handle });
    }

    pub fn reply_started(&self) {
        self.send(SessionEvent::ReplyStarted { session: self.handle });
    }

    #[must_use]
    pub fn reply_ended(&self) -> SessionCommands {
        self.send(SessionEvent::ReplyEnded { session: self.handle })
    }

    pub fn cut(&self) {
        self.dispatch(SessionChange::Cut);
    }

    pub fn cut_settled(&self, receipt_owed: bool) {
        self.dispatch(SessionChange::CutSettled { receipt_owed });
    }

    pub fn cut_played(&self) {
        self.dispatch(SessionChange::CutPlayed);
    }
}

impl Drop for SessionPort {
    fn drop(&mut self) {
        let mut state = self.world.state();
        let session = self.handle;
        let out = self
            .world
            .session_step(&mut state, SessionEvent::RunReleased { session });
        if out.effects[0] == Some(SessionCommand::StopCapture { session }) {
            call::step(
                &self.world,
                &mut state,
                CallEvent::Uplink {
                    run: session,
                    event: UplinkEvent::CaptureClosed,
                },
            );
            state.tools.clear();
            state.runs.remove(session.index, session.generation);
        }
    }
}

fn session_error(outcome: Option<Result<SessionOutcome, SessionError>>) -> Error {
    match outcome {
        Some(Err(error)) => map_error(error),
        _ => Error::Control,
    }
}

fn map_error(error: SessionError) -> Error {
    match error {
        SessionError::Input => Error::Input,
        SessionError::Control => Error::Control,
        SessionError::Deadline => Error::Deadline,
        SessionError::Playback => Error::Wyoming,
    }
}

#[cfg(test)]
mod tests;
