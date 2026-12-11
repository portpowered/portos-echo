//! Project timers and the parked session on the one paired A2UI surface.
use super::{A2ui, store::Store};
use crate::{
    bridge_endpoint::voice::{ParkChanges, Voice},
    bridge_wake::cron::{ScreenTimer, ScreenWakes, Timers},
};
use echo_screen_contract::a2ui::{
    ActionReport, Component, CreateSurface, DeleteSurface, ECHO_CATALOG_ID, Kind, ServerMessage, UpdateComponents,
    basic::Flex,
    echo::Timer,
    values::{Action, ActionEvent, ChildList, Common, Dynamic, EventAction},
};
use tokio::sync::watch;

const PREFIX: &str = "echo-wake-";
const LIST: &str = "echo-wake-list";
pub(super) const STOP: &str = "echo.stopWake";

#[derive(Clone)]
pub(super) struct TimerOwner {
    timers: Timers,
    voice: Option<Voice>,
}

pub(super) struct TimerWatch {
    owner: Timers,
    entries: watch::Receiver<ScreenWakes>,
    park: Option<ParkChanges>,
}

impl TimerWatch {
    pub(super) fn new(owner: TimerOwner) -> Self {
        Self {
            entries: owner.timers.screen_wakes(),
            park: owner.voice.as_ref().map(Voice::park_changes),
            owner: owner.timers,
        }
    }

    fn entries(&mut self) -> Vec<ScreenTimer> {
        let mut entries = self.entries.borrow_and_update().timers.clone();
        entries.extend(self.owner.screen_waiting());
        entries
    }
}

pub(super) async fn timers_changed(timers: Option<&mut TimerWatch>) {
    if let Some(timers) = timers {
        if let Some(park) = &mut timers.park {
            tokio::select! {
                _ = timers.entries.changed() => {}
                () = park.changed() => {}
            }
        } else {
            let _ = timers.entries.changed().await;
        }
    } else {
        std::future::pending::<()>().await;
    }
}

#[derive(Clone, Default)]
pub(super) struct Projection {
    owner: Option<Timers>,
    entries: Vec<ScreenTimer>,
    epoch: u64,
}

impl Projection {
    pub(super) fn replace_surface(&mut self) {
        self.epoch += 1;
    }

    fn surface_id(&self) -> String {
        format!("{PREFIX}surface-{}", self.epoch)
    }

    fn component_id(&self, entry: &ScreenTimer) -> String {
        format!("{PREFIX}{}-{}", self.epoch, entry.id.0)
    }

    fn components(&self) -> Vec<Component> {
        let tiles: Vec<_> = self
            .entries
            .iter()
            .map(|entry| tile(self.component_id(entry), entry))
            .collect();
        let list = Component {
            common: Common {
                id: LIST.into(),
                ..Common::default()
            },
            kind: Kind::Column(Flex {
                children: ChildList::Static(tiles.iter().map(|tile| tile.common.id.clone()).collect()),
                justify: None,
                align: None,
                weight: None,
            }),
        };
        std::iter::once(list).chain(tiles).collect()
    }

    pub(super) fn augment(&self, mut surface: CreateSurface) -> Option<ServerMessage> {
        if self.entries.is_empty() {
            return None;
        }
        surface.components.get_or_insert_default().extend(self.components());
        Some(ServerMessage::CreateSurface(surface))
    }

    pub(super) fn standalone(&self) -> Option<ServerMessage> {
        self.augment(CreateSurface {
            surface_id: self.surface_id(),
            catalog_id: Some(ECHO_CATALOG_ID.into()),
            send_data_model: None,
            components: None,
            data_model: None,
            metadata: None,
        })
    }
}

fn tile(id: String, entry: &ScreenTimer) -> Component {
    Component {
        common: Common {
            id,
            catalog_id: Some(ECHO_CATALOG_ID.into()),
            ..Common::default()
        },
        kind: Kind::Timer(Timer {
            label: Dynamic::Literal(entry.label.clone()),
            ends_at_ms: Dynamic::Literal(serde_json::Number::from(entry.ends_at_ms).as_f64().unwrap_or_default()),
            action: Some(Action::Event(EventAction {
                event: ActionEvent {
                    name: STOP.into(),
                    user_message: None,
                    context: None,
                },
            })),
        }),
    }
}

// The reserved component list is a complete projection carried by the existing
// component messages. The page keeps it apart from the agent's component tree.
pub(super) fn reserved(message: &ServerMessage) -> bool {
    if message.surface_id().is_some_and(|id| id.starts_with(PREFIX)) {
        return true;
    }
    let components = match message {
        ServerMessage::CreateSurface(create) => create.components.as_deref().unwrap_or_default(),
        ServerMessage::UpdateComponents(update) => &update.components,
        _ => return false,
    };
    components
        .iter()
        .any(|component| component.common.id.starts_with(PREFIX))
}

impl A2ui {
    pub(crate) fn attach_timers(&self, timers: Option<Timers>, voice: Option<Voice>) {
        self.inner
            .timer_owner
            .send_replace(timers.map(|timers| TimerOwner { timers, voice }));
    }

    pub(super) async fn sync_timers(&self, timers: Option<&mut TimerWatch>) {
        let mut store = self.inner.store.lock().await;
        let (owner, entries) = timers.map_or_else(
            || (None, Vec::new()),
            |timers| (Some(timers.owner.clone()), timers.entries()),
        );
        let projection = &mut store.timers;
        let same_owner = match (&projection.owner, &owner) {
            (Some(old), Some(new)) => old.same_owner(new),
            (None, None) => true,
            _ => false,
        };
        let was_empty = projection.entries.is_empty();
        if (same_owner || was_empty) && projection.entries == entries {
            projection.owner = owner;
            return;
        }
        let old_surface = projection.surface_id();
        if !same_owner || was_empty {
            projection.replace_surface();
        }
        projection.owner = owner;
        projection.entries = entries;
        if let Some(surface) = store.open() {
            let message = ServerMessage::UpdateComponents(UpdateComponents {
                surface_id: surface.id().into(),
                components: store.timers.components(),
            });
            let _ = self.inner.sender.send(&message, &store.replay()).await;
        } else {
            self.sync_standalone(&store, old_surface, was_empty).await;
        }
    }

    async fn sync_standalone(&self, store: &Store, old_surface: String, was_empty: bool) {
        let surface_id = store.timers.surface_id();
        let replaced = old_surface != surface_id;
        if !was_empty && (store.timers.entries.is_empty() || replaced) {
            let message = ServerMessage::DeleteSurface(DeleteSurface {
                surface_id: old_surface,
            });
            let _ = self.inner.sender.send(&message, &[]).await;
        }
        if was_empty || replaced {
            self.show_timer_surface(store).await;
        } else if !store.timers.entries.is_empty() {
            let message = ServerMessage::UpdateComponents(UpdateComponents {
                surface_id,
                components: store.timers.components(),
            });
            let _ = self.inner.sender.send(&message, &store.replay()).await;
        }
    }

    pub(super) async fn show_timer_surface(&self, store: &Store) {
        if let Some(message) = store.timers.standalone() {
            let _ = self.inner.sender.send(&message, std::slice::from_ref(&message)).await;
        }
    }

    pub(super) async fn hide_timer_surface(&self, store: &Store) {
        if store.open().is_none() && !store.timers.entries.is_empty() {
            let message = ServerMessage::DeleteSurface(DeleteSurface {
                surface_id: store.timers.surface_id(),
            });
            let _ = self.inner.sender.send(&message, &[]).await;
        }
    }

    pub(super) async fn stop_timer(&self, action: &ActionReport) {
        let store = self.inner.store.lock().await;
        let projection = &store.timers;
        let current = store
            .open()
            .map_or_else(|| projection.surface_id(), |open| open.id().to_owned());
        let owner = self.inner.timer_owner.borrow();
        let stopped = action.surface_id == current
            && owner
                .as_ref()
                .zip(projection.owner.as_ref())
                .is_some_and(|(live, projected)| {
                    live.timers.same_owner(projected)
                        && projection.entries.iter().any(|entry| {
                            projection.component_id(entry) == action.source_component_id
                                && live.timers.stop_from_screen(&entry.id)
                        })
                });
        self.action_row(
            &action.name,
            &action.surface_id,
            if stopped { "bridge" } else { "refused" },
        );
    }
}
