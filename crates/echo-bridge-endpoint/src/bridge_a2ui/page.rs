//! What the page posts to `/a2ui/actions`: its own `echo.*` reports, the
//! agent's actions and renderer errors. Close, gallery moves and scrolls stay
//! in the bridge; an agent action goes to a model (design 4.4).
use super::{A2ui, Reason, wakes};
use echo_screen_contract::a2ui::{
    ActionReport, ClientMessage, RendererError,
    page::{EMBED_REFUSED, MediaState, PageReport, PlacedAt, RENDER_FAILED, Shape},
};
use serde_json::json;
use tokio::time::Instant;

impl A2ui {
    pub(super) async fn received(&self, message: ClientMessage) {
        match message {
            ClientMessage::Action(action) if action.name == wakes::STOP => self.stop_timer(&action).await,
            ClientMessage::Action(action) => match PageReport::read(&action) {
                None => self.agent_action(action).await,
                Some(Ok(report)) => self.report(&action, report).await,
                Some(Err(_)) => {}
            },
            ClientMessage::Error(error) => self.renderer_error(&error).await,
            ClientMessage::RendererFunctionResponse(_) => {}
        }
    }

    async fn report(&self, action: &ActionReport, report: PageReport) {
        let id = action.surface_id.as_str();
        let mut store = self.inner.store.lock().await;
        let component = store
            .surface(id)
            .and_then(|open| open.component(&action.source_component_id));
        match report {
            PageReport::Rendered(shape) => {
                self.rendered_row(id, component, shape);
                let looping = store
                    .open_mut()
                    .filter(|open| open.id() == id)
                    .map(|open| open.rendered(Instant::now()));
                if looping == Some(true) {
                    self.delete(&mut store, Some(id), Reason::CrashLoop).await;
                }
            }
            PageReport::Media(media) => {
                let state = match media.state {
                    MediaState::Playing => "media_playing",
                    MediaState::Paused => "media_paused",
                    MediaState::Resumed => "media_resumed",
                    MediaState::Ended => "media_ended",
                };
                let reason = media
                    .reason
                    .and_then(|reason| serde_json::to_value(reason).ok())
                    .and_then(|reason| reason.as_str().map(str::to_owned));
                self.page_row(state, id, component, reason.as_deref());
                let open = store.open_mut().filter(|open| open.id() == id);
                if open.is_some_and(|open| open.media_changed(media.state, media.reason, Instant::now())) {
                    self.inner.changed.notify_one();
                }
            }
            PageReport::Close => {
                self.action_row(&action.name, id, "bridge");
                self.delete(&mut store, Some(id), Reason::Touch).await;
            }
            PageReport::Gallery(moved) => {
                self.action_row(&action.name, id, "bridge");
                if let Some(open) = store.open_mut().filter(|open| open.id() == id) {
                    open.touched = Instant::now();
                    if open.move_gallery(moved.index) {
                        self.keep(&store).await;
                        self.surface_row(&store, "updated", id);
                    }
                }
                self.inner.changed.notify_one();
            }
            PageReport::Placed(placed) => self.placed_row(id, placed),
            // A scroll by touch counts as a touch for the idle close.
            PageReport::Scroll => {
                self.action_row(&action.name, id, "bridge");
                if let Some(open) = store.open_mut().filter(|open| open.id() == id) {
                    open.touched = Instant::now();
                }
                self.inner.changed.notify_one();
            }
        }
    }

    async fn renderer_error(&self, error: &RendererError) {
        let Some(id) = error.surface_id.as_deref() else {
            return;
        };
        let mut store = self.inner.store.lock().await;
        let component = None;
        match error.code.as_str() {
            RENDER_FAILED => {
                self.page_row("render_failed", id, component, None);
                self.delete(&mut store, Some(id), Reason::RenderFailed).await;
            }
            EMBED_REFUSED => {
                self.page_row("embed_refused", id, component, None);
                if store.open().is_some_and(|open| open.id() == id) {
                    let text = format!(
                        "Screen note EMBED_REFUSED on surface {id}: the video's owner does not allow it to play on \
                         the Echo. Tell the user and offer another video."
                    );
                    self.notify(EMBED_REFUSED, id, text);
                }
            }
            _ => {}
        }
    }

    /// `a2ui.page`: the report, the surface and the component's name.
    fn page_row(&self, report: &str, id: &str, component: Option<&str>, reason: Option<&str>) {
        let mut row = json!({ "report": report, "surface_id": id, "component": component });
        if let Some(reason) = reason {
            row["reason"] = json!(reason);
        }
        self.trace("a2ui.page", row);
    }

    /// `a2ui.page` for a drawn surface: what it is made of, structure only
    /// (types, the type tree, pictures and picture rows), never a value.
    fn rendered_row(&self, id: &str, component: Option<&str>, shape: Shape) {
        let mut row = serde_json::to_value(shape.clean()).unwrap_or_default();
        row["report"] = json!("rendered");
        row["surface_id"] = json!(id);
        row["component"] = json!(component);
        self.trace("a2ui.page", row);
    }

    /// `a2ui.page` for where the page put a surface and what it measured (why
    /// there was no slot, sizes in CSS px): content-free, for the trace only.
    fn placed_row(&self, id: &str, placed: PlacedAt) {
        let mut row = serde_json::to_value(placed).unwrap_or_default();
        row["report"] = json!("placed");
        row["surface_id"] = json!(id);
        self.trace("a2ui.page", row);
    }

    /// `a2ui.action`: the action's name, its surface and where it went.
    pub(super) fn action_row(&self, name: &str, id: &str, routed: &str) {
        self.trace(
            "a2ui.action",
            json!({ "name": name, "surface_id": id, "routed": routed }),
        );
    }

    /// An agent action counts as a touch, then goes to a model with the
    /// surface's data model. An action for a surface that is gone is refused.
    async fn agent_action(&self, action: ActionReport) {
        let text = {
            let mut store = self.inner.store.lock().await;
            let Some(open) = store.open_mut().filter(|open| open.id() == action.surface_id) else {
                self.action_row(&action.name, &action.surface_id, "refused");
                return;
            };
            open.touched = Instant::now();
            self.inner.changed.notify_one();
            super::route::text(&action, open.model())
        };
        self.route(&action.name, &action.surface_id, text);
    }
}
