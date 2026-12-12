//! The one live surface: its header, components and data model, kept so a
//! reopened page can be rebuilt with one `createSurface` (design 4.1, 4.4),
//! and what its media does, which sets when the surface closes.
use super::Reason;
use echo_screen_contract::a2ui::{
    Component, CreateSurface, Kind, ServerMessage, UpdateComponents, UpdateDataModel,
    page::{MediaReason, MediaState, Placement},
    values::Dynamic,
};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, VecDeque};
use tokio::time::{Duration, Instant};

/// Three draws of one surface within this window are a crash loop.
const CRASH_WINDOW: Duration = Duration::from_secs(30);
const CRASH_DRAWS: usize = 3;
/// An ended video or song stays this long, then its surface closes (design 4.4).
pub(super) const END_HOLD: Duration = Duration::from_secs(5);
/// Playing media holds the idle close off, but never longer than this after
/// it first played.
pub(super) const MEDIA_CAP: Duration = Duration::from_mins(30);
/// The surface's main component is the first of these it holds.
const MAIN: [&str; 6] = ["CameraStream", "WebVideo", "Video", "AudioPlayer", "Gallery", "Map"];
const PLAYS: [&str; 3] = ["WebVideo", "Video", "AudioPlayer"];

/// What the surface's media does, from the page's reports and the voice's controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Media {
    /// Nothing has played yet.
    None,
    /// Playing, or held only while the user talks or the Echo answers.
    Playing,
    /// Paused by a touch or by voice.
    Paused,
    /// Played to its end at this instant.
    Ended(Instant),
}

impl Media {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Playing => "playing",
            Self::Paused => "paused",
            Self::Ended(_) => "ended",
        }
    }
}

/// Clone a store to check a batch against what it would leave on screen.
#[derive(Clone)]
pub(super) struct Surface {
    header: CreateSurface,
    components: Vec<Component>,
    model: Map<String, Value>,
    pub(super) touched: Instant,
    rendered: VecDeque<Instant>,
    media: Media,
    /// When the media first played; the cap counts from here.
    played: Option<Instant>,
}

impl Surface {
    fn new(create: &CreateSurface) -> Self {
        let mut header = create.clone();
        let components = header.components.take().unwrap_or_default();
        let model = header.data_model.take().unwrap_or_default();
        Self {
            header,
            components,
            model,
            touched: Instant::now(),
            rendered: VecDeque::new(),
            media: Media::None,
            played: None,
        }
    }

    pub(super) fn id(&self) -> &str {
        &self.header.surface_id
    }

    pub(super) fn catalog(&self) -> Option<&str> {
        self.header.catalog_id.as_deref()
    }

    /// Where its `createSurface` asked it to go; checked before it was kept.
    pub(super) fn placement(&self) -> Placement {
        Placement::of(&self.header).unwrap_or_default()
    }

    pub(super) fn components(&self) -> &[Component] {
        &self.components
    }

    fn update(&mut self, update: &UpdateComponents) {
        for component in &update.components {
            match self
                .components
                .iter_mut()
                .find(|kept| kept.common.id == component.common.id)
            {
                Some(kept) => kept.clone_from(component),
                None => self.components.push(component.clone()),
            }
        }
    }

    /// Component names and how many of each the surface holds.
    pub(super) fn counts(&self) -> BTreeMap<&'static str, u32> {
        let mut counts = BTreeMap::new();
        for component in &self.components {
            *counts.entry(component.kind.name()).or_insert(0) += 1;
        }
        counts
    }

    /// Pictures across the surface's galleries, when it has one.
    pub(super) fn images(&self) -> Option<usize> {
        let galleries = self.components.iter().filter_map(|component| match &component.kind {
            Kind::Gallery(gallery) => Some(gallery.images.len()),
            _ => None,
        });
        galleries.reduce(|sum, count| sum + count)
    }

    /// The component name behind a page report's source id.
    pub(super) fn component(&self, id: &str) -> Option<&'static str> {
        self.components
            .iter()
            .find(|component| component.common.id == id)
            .map(|component| component.kind.name())
    }

    /// The surface's main component: `CameraStream`, `WebVideo`, `Video`,
    /// `AudioPlayer`, `Gallery` or `Map`, in that order, when it holds one.
    pub(super) fn kind(&self) -> Option<&'static str> {
        MAIN.into_iter().find(|main| self.holds(&[main]))
    }

    /// True when the surface holds a component with one of these names.
    pub(super) fn holds(&self, names: &[&str]) -> bool {
        self.components
            .iter()
            .any(|component| names.contains(&component.kind.name()))
    }

    /// True when the surface holds something that plays.
    pub(super) fn plays(&self) -> bool {
        self.holds(&PLAYS)
    }

    pub(super) fn media(&self) -> Media {
        self.media
    }

    /// Apply one media report or voice control; true when the close moved.
    /// A pause while the user talks or the Echo answers is a hold, not a pause.
    pub(super) fn media_changed(&mut self, state: MediaState, reason: Option<MediaReason>, now: Instant) -> bool {
        let next = match state {
            MediaState::Playing | MediaState::Resumed => Media::Playing,
            MediaState::Paused if matches!(reason, Some(MediaReason::Listening | MediaReason::Speaking)) => {
                return false;
            }
            MediaState::Paused => Media::Paused,
            MediaState::Ended if matches!(self.media, Media::Ended(_)) => return false,
            MediaState::Ended => Media::Ended(now),
        };
        if next == Media::Playing {
            self.played.get_or_insert(now);
        }
        if next == Media::Paused {
            self.touched = now;
        }
        let moved = next != self.media;
        self.media = next;
        moved
    }

    /// When this surface closes and why (design 4.4): `END_HOLD` after its
    /// media ended; `MEDIA_CAP` after it first played while it plays, touched
    /// or not; otherwise `idle` after its last touch.
    pub(super) fn deadline(&self, idle: Duration) -> (Instant, Reason) {
        match (self.media, self.played) {
            (Media::Ended(at), _) => (at + END_HOLD, Reason::Ended),
            (Media::Playing, Some(played)) => (played + MEDIA_CAP, Reason::MediaCap),
            _ => (self.touched + idle, Reason::Idle),
        }
    }

    /// The first gallery's index moved by touch: kept where the gallery reads it.
    pub(super) fn move_gallery(&mut self, index: u32) -> bool {
        let Some(gallery) = self
            .components
            .iter_mut()
            .find_map(|component| match &mut component.kind {
                Kind::Gallery(gallery) => Some(gallery),
                _ => None,
            })
        else {
            return false;
        };
        match &gallery.index {
            Some(Dynamic::Binding(binding)) => {
                let path = binding.path.clone();
                set(&mut self.model, Some(&path), Value::from(index));
            }
            _ => gallery.index = Some(Dynamic::Literal(f64::from(index))),
        }
        true
    }

    /// Record one draw; true when the surface drew `CRASH_DRAWS` times in the window.
    pub(super) fn rendered(&mut self, now: Instant) -> bool {
        while self
            .rendered
            .front()
            .is_some_and(|first| now.duration_since(*first) > CRASH_WINDOW)
        {
            self.rendered.pop_front();
        }
        self.rendered.push_back(now);
        self.rendered.len() >= CRASH_DRAWS
    }

    pub(super) fn model(&self) -> &Map<String, Value> {
        &self.model
    }

    /// The one `createSurface` that rebuilds this surface as it is now.
    fn replay(&self) -> CreateSurface {
        let mut create = self.header.clone();
        create.components = (!self.components.is_empty()).then(|| self.components.clone());
        create.data_model = (!self.model.is_empty()).then(|| self.model.clone());
        create
    }
}

#[derive(Clone, Default)]
pub(super) struct Store {
    open: Option<Surface>,
    pub(super) timers: super::wakes::Projection,
}

impl Store {
    pub(super) fn open(&self) -> Option<&Surface> {
        self.open.as_ref()
    }

    pub(super) fn open_mut(&mut self) -> Option<&mut Surface> {
        self.open.as_mut()
    }

    /// The open surface when it is `id`.
    pub(super) fn surface(&self, id: &str) -> Option<&Surface> {
        self.open.as_ref().filter(|surface| surface.id() == id)
    }

    /// Apply one message that passed validation. Returns false for a message
    /// about a surface that is not open, which then changes nothing.
    pub(super) fn apply(&mut self, message: &ServerMessage) -> bool {
        if let ServerMessage::CreateSurface(create) = message {
            self.timers.replace_surface();
            self.open = Some(Surface::new(create));
            return true;
        }
        let Some(surface) = self
            .open
            .as_mut()
            .filter(|surface| Some(surface.id()) == message.surface_id())
        else {
            return false;
        };
        match message {
            ServerMessage::UpdateComponents(update) => surface.update(update),
            ServerMessage::UpdateDataModel(UpdateDataModel { path, value, .. }) => {
                set(&mut surface.model, path.as_deref(), value.clone());
            }
            ServerMessage::DeleteSurface(_) => {
                self.open = None;
                self.timers.replace_surface();
            }
            ServerMessage::CreateSurface(_) | ServerMessage::CallRendererFunction(_) => return true,
        }
        if let Some(surface) = &mut self.open {
            surface.touched = Instant::now();
        }
        true
    }

    /// What a stream that opens now must receive: the open surface, or nothing.
    pub(super) fn replay(&self) -> Vec<ServerMessage> {
        match self.open.as_ref().map(Surface::replay) {
            Some(create) => {
                vec![
                    self.timers
                        .augment(create.clone())
                        .unwrap_or(ServerMessage::CreateSurface(create)),
                ]
            }
            _ => self.timers.standalone().into_iter().collect(),
        }
    }
}

/// Set `value` at the JSON Pointer `path`; `null` deletes it. No path, `""` or
/// `"/"` replaces the whole model with an object value.
pub(super) fn set(model: &mut Map<String, Value>, path: Option<&str>, value: Value) {
    let tokens: Vec<String> = match path.unwrap_or_default() {
        "" | "/" => {
            match value {
                Value::Object(root) => *model = root,
                Value::Null => model.clear(),
                _ => {}
            }
            return;
        }
        pointer => pointer
            .trim_start_matches('/')
            .split('/')
            .map(|token| token.replace("~1", "/").replace("~0", "~"))
            .collect(),
    };
    let Some((last, parents)) = tokens.split_last() else {
        return;
    };
    let mut node = model;
    for token in parents {
        let child = node.entry(token.clone()).or_insert_with(|| Value::Object(Map::new()));
        if !child.is_object() {
            *child = Value::Object(Map::new());
        }
        let Value::Object(next) = child else {
            return;
        };
        node = next;
    }
    if value.is_null() {
        node.remove(last);
    } else {
        node.insert(last.clone(), value);
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
