use super::{Controller, SessionPort};
use echo_core_api::{SessionEvent, SessionHandle, SessionOutcome};
use tokio::time::Instant;

impl SessionPort {
    pub(crate) fn park(&self, until: Instant) -> Option<SessionHandle> {
        self.world.park(self.handle, until).then_some(self.handle)
    }
}

impl Controller {
    pub(crate) fn park(&self, session: SessionHandle, until: Instant) -> bool {
        self.session_step(
            &mut self.state(),
            SessionEvent::Parked {
                session,
                until: until.into_std(),
            },
        )
        .outcome
            == Some(Ok(SessionOutcome::Applied))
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
}
