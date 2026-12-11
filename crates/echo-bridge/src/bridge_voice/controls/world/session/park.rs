use super::{Controller, SessionPort};
use echo_core_api::{SessionEvent, SessionHandle, SessionOutcome};
use std::sync::Arc;
use tokio::time::Instant;

impl SessionPort {
    pub(crate) fn park(&self, until: Instant) -> Option<SessionHandle> {
        self.world.park(self.handle, until).then_some(self.handle)
    }

    pub(crate) fn parking(&self) -> bool {
        self.world
            .state()
            .world
            .pacer
            .session
            .parked()
            .is_some_and(|(handle, _)| handle == self.handle)
    }
}

impl Controller {
    pub(crate) fn run_token(&self) -> Option<Arc<()>> {
        let state = self.state();
        let handle = state.world.pacer.session.view().session?;
        state.runs.get(handle.index, handle.generation).cloned()
    }
    pub(crate) fn park(&self, session: SessionHandle, until: Instant) -> bool {
        let accepted = self
            .session_step(
                &mut self.state(),
                SessionEvent::Parked {
                    session,
                    until: until.into_std(),
                },
            )
            .outcome
            == Some(Ok(SessionOutcome::Applied));
        if accepted {
            self.park_changed.send_replace(());
        }
        accepted
    }

    pub(crate) fn unpark(&self, session: SessionHandle) -> bool {
        self.session_step(&mut self.state(), SessionEvent::Unparked { session })
            .outcome
            == Some(Ok(SessionOutcome::Applied))
    }

    pub(crate) fn parked_until(&self) -> Option<Instant> {
        let (_, until) = self.state().world.pacer.session.parked()?;
        Some(Instant::from_std(until))
    }

    pub(crate) fn camera_epoch(&self) -> Option<u64> {
        self.state().world.pacer.session.camera_epoch()
    }

    pub(crate) fn park_changes(&self) -> tokio::sync::watch::Receiver<()> {
        self.park_changed.subscribe()
    }
}
