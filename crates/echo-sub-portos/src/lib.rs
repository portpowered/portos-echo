//! Each open Port OS grant owner's access fence.
//!
//! World keeps whether the committed grant is blocked, the scope generation,
//! the tool scopes Port OS denied in it and the failure latches. The grant
//! service keeps the auth client and its secrets, applies the returned record
//! commands after the World guard is released, and reads its grant's view.
//! A retired handle reads as blocked, so a late caller cannot use a grant
//! another owner replaced.
use echo_core_api::{
    Broken, CommandKind, Commands, Event, EventKind, GrantFailure, GrantHandle, GrantView, MAX_GRANTS,
    MAX_SCOPE_DENIALS, MAX_TOOL_NAME, Now, PortosCommand, PortosEvent, PortosView, Subsystem,
};
use std::{num::NonZeroU64, time::Duration};

pub struct Portos;

#[derive(Debug)]
struct Slot {
    generation: u64,
    open: bool,
    view: GrantView,
    denied: Vec<(String, &'static str)>,
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            generation: 0,
            open: false,
            view: GrantView::RETIRED,
            denied: Vec::with_capacity(MAX_SCOPE_DENIALS),
        }
    }
}

impl Slot {
    fn reset(&mut self, generation: u64) {
        self.generation = generation;
        self.open = true;
        self.view = GrantView {
            blocked: false,
            ..GrantView::RETIRED
        };
        self.denied.clear();
    }

    fn close(&mut self) {
        self.open = false;
        self.view = GrantView::RETIRED;
        self.denied.clear();
    }

    /// Apply an event of this open grant; false when it changes nothing.
    fn apply(&mut self, event: PortosEvent<'_>, out: &mut Option<PortosCommand>) -> bool {
        match event {
            PortosEvent::Open => false,
            PortosEvent::Close { .. } => {
                self.close();
                true
            }
            PortosEvent::Block { .. } => {
                self.view.blocked = true;
                true
            }
            PortosEvent::Unauthorized { .. } => {
                if !self.view.blocked {
                    *out = Some(PortosCommand::RecordRelink);
                }
                self.view.blocked = true;
                true
            }
            PortosEvent::Admit { new_link, .. } => self.admit(new_link),
            PortosEvent::ScopeDenied {
                generation,
                tool,
                scope,
                ..
            } => self.deny(generation, tool, scope, out),
            PortosEvent::Failed { part, .. } => {
                match part {
                    GrantFailure::Trace => {
                        self.view.trace_failed = true;
                        self.view.blocked = true;
                    }
                    GrantFailure::Screen => self.view.screen_failed = true,
                }
                true
            }
        }
    }

    /// A new link starts the next scope generation; a generation that cannot
    /// advance keeps the grant blocked.
    fn admit(&mut self, new_link: bool) -> bool {
        if new_link {
            let Some(generation) = self.view.scope_generation.checked_add(1) else {
                return false;
            };
            self.view.scope_generation = generation;
            self.view.denials = 0;
            self.denied.clear();
        }
        self.view.blocked = false;
        true
    }

    fn deny(&mut self, generation: u64, tool: &str, scope: &'static str, out: &mut Option<PortosCommand>) -> bool {
        if generation != self.view.scope_generation || self.view.blocked {
            return false;
        }
        if self
            .denied
            .iter()
            .any(|(known, denied)| known == tool && *denied == scope)
        {
            return true;
        }
        self.view.denials = self.view.denials.saturating_add(1);
        if self.denied.len() < MAX_SCOPE_DENIALS && tool.len() <= MAX_TOOL_NAME {
            self.denied.push((tool.to_owned(), scope));
            *out = Some(PortosCommand::RecordScopeDenial);
        }
        true
    }
}

#[derive(Debug, Default)]
pub struct State {
    slots: [Slot; MAX_GRANTS],
    generation: u64,
    view: PortosView,
}

impl State {
    #[must_use]
    pub fn view(&self) -> PortosView {
        self.view
    }

    /// The grant's status; a retired or unknown handle reads as blocked.
    #[must_use]
    pub fn grant(&self, grant: GrantHandle) -> GrantView {
        self.slot(grant).map_or(GrantView::RETIRED, |slot| slot.view)
    }

    /// The handle the most recent `Open` bound.
    #[must_use]
    pub fn newest(&self) -> Option<GrantHandle> {
        let (index, slot) = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.open)
            .max_by_key(|(_, slot)| slot.generation)?;
        Some(GrantHandle {
            index: u8::try_from(index).ok()?,
            generation: NonZeroU64::new(slot.generation)?,
        })
    }

    fn slot(&self, grant: GrantHandle) -> Option<&Slot> {
        self.slots
            .get(usize::from(grant.index))
            .filter(|slot| slot.open && slot.generation == grant.generation.get())
    }

    fn slot_mut(&mut self, grant: GrantHandle) -> Option<&mut Slot> {
        self.slots
            .get_mut(usize::from(grant.index))
            .filter(|slot| slot.open && slot.generation == grant.generation.get())
    }

    /// Bind the next generation to a free slot, or retire the oldest owner.
    fn open(&mut self) {
        let Some(generation) = self.generation.checked_add(1) else {
            self.view.ignored = self.view.ignored.saturating_add(1);
            return;
        };
        if self.slots.iter().all(|slot| slot.open) {
            self.view.evicted = self.view.evicted.saturating_add(1);
            self.view.open = self.view.open.saturating_sub(1);
        }
        // A free slot first, else the oldest owner.
        let Some(slot) = self.slots.iter_mut().min_by_key(|slot| (slot.open, slot.generation)) else {
            return;
        };
        self.generation = generation;
        slot.reset(generation);
        self.view.open = self.view.open.saturating_add(1);
        self.view.opened = self.view.opened.saturating_add(1);
    }

    fn apply(&mut self, event: PortosEvent<'_>, out: &mut Option<PortosCommand>) {
        let grant = match event {
            PortosEvent::Open => return self.open(),
            PortosEvent::Close { grant }
            | PortosEvent::Block { grant }
            | PortosEvent::Unauthorized { grant }
            | PortosEvent::Admit { grant, .. }
            | PortosEvent::ScopeDenied { grant, .. }
            | PortosEvent::Failed { grant, .. } => grant,
        };
        let applied = self.slot_mut(grant).is_some_and(|slot| slot.apply(event, out));
        if !applied {
            self.view.ignored = self.view.ignored.saturating_add(1);
        } else if matches!(event, PortosEvent::Close { .. }) {
            self.view.open = self.view.open.saturating_sub(1);
        }
    }
}

fn broken(field: &'static str, expected: &'static str, actual: &'static str) -> Result<(), Broken> {
    Err(Broken {
        field,
        expected,
        actual,
    })
}

impl Subsystem for Portos {
    type State = State;
    const INPUTS: &'static [EventKind] = &[EventKind::Portos];
    const OUTPUTS: &'static [CommandKind] = &[CommandKind::RecordRelink, CommandKind::RecordScopeDenial];

    fn on_event(state: &mut State, event: &mut Event<'_>, _now: Now, out: &mut Commands) {
        if let Event::Portos(event) = event {
            state.apply(*event, &mut out.portos().command);
        }
    }

    /// Grant status has no deadline of its own; the service owns its request timeouts.
    fn next_deadline(_state: &State) -> Option<Duration> {
        None
    }

    fn check(state: &State) -> Result<(), Broken> {
        let open = state.slots.iter().filter(|slot| slot.open).count();
        if u64::try_from(open).ok() != Some(state.view.open) {
            return broken("portos.open", "one count per open grant", "mismatch");
        }
        for slot in &state.slots {
            if slot.generation > state.generation {
                return broken("portos.generation", "issued generation", "future generation");
            }
            if !slot.open && (slot.view != GrantView::RETIRED || !slot.denied.is_empty()) {
                return broken("portos.retired", "blocked with no denials", "state held");
            }
            let kept = u64::try_from(slot.denied.len()).unwrap_or(u64::MAX);
            if slot.denied.len() > MAX_SCOPE_DENIALS || kept > slot.view.denials {
                return broken("portos.denials", "at most 64 kept, all counted", "out of range");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
