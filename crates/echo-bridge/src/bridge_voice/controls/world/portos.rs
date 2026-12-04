//! The controller holds each Port OS grant owner's access fence. The grant
//! steps World synchronously and records the returned command after the guard
//! is released, so no borrow crosses an await or the trace lock.
use super::{Controller, State};
use echo_core_api::{Commands, Event, GrantHandle, GrantView, PortosCommand, PortosEvent};
use std::sync::Arc;

impl Controller {
    fn portos_step(&self, state: &mut State, event: PortosEvent<'_>) -> Option<PortosCommand> {
        let mut out = Commands::default();
        state.world.step(&mut Event::Portos(event), &mut out);
        self.check_step(state);
        out.take_portos()
    }
}

/// One grant owner's lease on its World slot. Dropping it retires the slot,
/// so a caller still holding the old grant reads it as blocked.
pub(crate) struct GrantPort {
    world: Arc<Controller>,
    grant: GrantHandle,
}

impl GrantPort {
    pub(crate) fn open(world: Arc<Controller>) -> Option<Self> {
        let grant = {
            let mut state = world.state();
            let opened = state.world.portos.view().opened;
            world.portos_step(&mut state, PortosEvent::Open);
            if state.world.portos.view().opened == opened {
                return None;
            }
            state.world.portos.newest()?
        };
        Some(Self { world, grant })
    }

    pub(crate) fn send<'a>(&self, event: impl FnOnce(GrantHandle) -> PortosEvent<'a>) -> Option<PortosCommand> {
        self.world.portos_step(&mut self.world.state(), event(self.grant))
    }

    pub(crate) fn view(&self) -> GrantView {
        self.world.state().world.portos.grant(self.grant)
    }
}

impl Drop for GrantPort {
    fn drop(&mut self) {
        self.send(|grant| PortosEvent::Close { grant });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use echo_core_api::MAX_GRANTS;

    #[test]
    fn grant_ports_keep_their_own_fence_and_retire_on_drop() {
        let world = Controller::new();
        let first = GrantPort::open(world.clone()).unwrap();
        let second = GrantPort::open(world.clone()).unwrap();
        assert_eq!(
            first.send(|grant| PortosEvent::Unauthorized { grant }),
            Some(PortosCommand::RecordRelink)
        );
        assert!(first.view().blocked);
        assert!(!second.view().blocked);
        let denied = |grant| PortosEvent::ScopeDenied {
            grant,
            generation: 0,
            tool: "control",
            scope: "message:send",
        };
        // A blocked grant records no denial; the other grant records its first.
        assert_eq!(first.send(denied), None);
        assert_eq!(second.send(denied), Some(PortosCommand::RecordScopeDenial));
        assert_eq!(second.send(denied), None);
        assert_eq!(second.view().denials, 1);
        let retired = first.grant;
        drop(first);
        let state = world.state();
        assert_eq!(state.world.portos.grant(retired), GrantView::RETIRED);
        assert_eq!(state.world.portos.view().open, 1);
        assert_eq!(state.world.check(), Ok(()));
    }

    #[test]
    fn an_owner_past_the_bound_retires_the_oldest_grant() {
        let world = Controller::new();
        let ports: Vec<_> = (0..=MAX_GRANTS)
            .map(|_| GrantPort::open(world.clone()).unwrap())
            .collect();
        assert_eq!(ports[0].view(), GrantView::RETIRED);
        assert!(ports[1..].iter().all(|port| !port.view().blocked));
        let view = world.state().world.portos.view();
        assert_eq!((view.open, view.opened, view.evicted), (4, 5, 1));
    }
}
