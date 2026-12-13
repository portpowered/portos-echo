//! What a paired page says its pack stage did: the face it was asked for, the
//! clip it put in view, the face it holds, or the clip it gave up on. Every
//! field is a fixed word, a pack file name or a number, so a report is
//! content-free and the bridge traces it as it is. The path lives here, not in
//! the contract: only this server and the page use it.
use super::{HttpState, authorized, json_body};
use axum::{
    extract::{Request, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};

pub(crate) const PATH: &str = "/_screen/stage";

/// Reports waiting for the bridge; a page past this is answered 503.
pub(crate) const CAPACITY: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageEvent {
    /// A face was asked for; `revealed` follows once it is in view.
    Requested,
    /// The clip, or with no clip the rest still, is in view.
    Revealed,
    /// A rising face stopped on its peak, `at_ms` into its clip.
    Held,
    /// The stage gave up on the clip, and the pack with it.
    Failed,
    /// What paints at the face's centre, or every picture in the document.
    Layers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmotePart {
    Rise,
    Fall,
}

/// How an element on the stage is drawn when a face holds: CSS keywords and
/// an opacity percentage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageLook {
    /// The pack file a video last loaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    pub hidden: bool,
    pub display: String,
    pub visibility: String,
    pub opacity: u8,
}

/// One element that paints, for `layers`: a tag, an id or classes, a file's
/// base name, CSS keywords and whole pixels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageLayer {
    pub tag: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The computed `z-index`: `auto` or a whole number.
    pub z: String,
    pub opacity: u8,
    pub visibility: String,
    pub display: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_ms: Option<u32>,
}

/// Layers in one report.
pub const LAYERS_MAX: usize = 16;
/// A report traces as one row, under the bridge's 4 KiB row limit.
pub const REPORT_BYTES_MAX: usize = 3584;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageReport {
    pub event: StageEvent,
    /// The state of the frame the page shows, such as `emotion`.
    pub frame: String,
    /// The pack state whose clips are on the stage, such as `emotion` while a
    /// face rises, holds or falls; empty before any.
    pub showing: String,
    /// The pack file, such as `face-angry.webm`; null for the rest still.
    #[serde(default)]
    pub clip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<EmotePart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<u32>,
    /// On `revealed`: the VRM emote whose first frame is drawn, `at_ms` after
    /// the page was asked for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emote: Option<String>,
    /// Why a clip failed: `error`, `play`, `source` or `still`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The media error code, or the name of the play rejection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// On `held`: how the face holds, `loop` while its clip plays on between
    /// `from_ms` and `to_ms`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_ms: Option<u32>,
    /// On `held`: where the face's clip was when it reached its peak.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready_state: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<bool>,
    /// On `held`: the peak frame stands on the pose canvas, not the clip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen: Option<bool>,
    /// On `held`: the bright-pixel centre of the pose, in the clip's pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub centroid_x: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub centroid_y: Option<u32>,
    /// On `held`: the pose canvas, the face's clip and the other clip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose: Option<StageLook>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<StageLook>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other: Option<StageLook>,
    /// On `layers`: `point`, topmost first at `point_x`, `point_y`, or
    /// `media`, in document order; `dropped` more did not fit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<String>,
    /// On `layers`: a random number per page load, and its visibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point_x: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point_y: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layers: Option<Vec<StageLayer>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped: Option<u32>,
}

fn word(value: &str) -> bool {
    value.len() <= 32 && value.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

fn keyword(value: &str) -> bool {
    (1..=32).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
}

fn file(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && !value.starts_with('.')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

impl StageLook {
    fn valid(&self) -> bool {
        self.clip.as_deref().is_none_or(file)
            && keyword(&self.display)
            && keyword(&self.visibility)
            && self.opacity <= 100
    }
}

impl StageLayer {
    fn valid(&self) -> bool {
        let tag = (1..=16).contains(&self.tag.len())
            && self.tag.starts_with(|c: char| c.is_ascii_lowercase())
            && self
                .tag
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        let name = |value: &str| {
            (1..=48).contains(&value.len())
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        };
        let z = self.z == "auto" || self.z == "other" || (self.z.len() <= 11 && self.z.parse::<i32>().is_ok());
        let pixels = [self.x, self.y, self.w, self.h]
            .iter()
            .all(|value| value.unsigned_abs() <= 100_000);
        tag && self.name.as_deref().is_none_or(name)
            && self.file.as_deref().is_none_or(file)
            && z
            && self.opacity <= 100
            && keyword(&self.visibility)
            && keyword(&self.display)
            && pixels
    }
}

impl StageReport {
    fn valid(&self) -> bool {
        let name = |value: &str| {
            (1..=40).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        };
        !self.frame.is_empty()
            && word(&self.frame)
            && word(&self.showing)
            && self.clip.as_deref().is_none_or(file)
            && self.emote.as_deref().is_none_or(|emote| {
                (1..=40).contains(&emote.len())
                    && emote
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            })
            && self
                .reason
                .as_deref()
                .is_none_or(|reason| !reason.is_empty() && word(reason))
            && self.detail.as_deref().is_none_or(name)
            && self.mode.as_deref().is_none_or(|mode| !mode.is_empty() && word(mode))
            && [&self.pose, &self.face, &self.other]
                .into_iter()
                .all(|look| look.as_ref().is_none_or(StageLook::valid))
            && self
                .probe
                .as_deref()
                .is_none_or(|probe| !probe.is_empty() && word(probe))
            && self
                .visibility_state
                .as_deref()
                .is_none_or(|state| !state.is_empty() && word(state))
            && self
                .layers
                .as_ref()
                .is_none_or(|layers| layers.len() <= LAYERS_MAX && layers.iter().all(StageLayer::valid))
            && serde_json::to_vec(self).is_ok_and(|bytes| bytes.len() <= REPORT_BYTES_MAX)
    }
}

/// `POST /_screen/stage?token=`: one report, under the same checks as `/actions`.
pub(crate) async fn post(State(state): State<HttpState>, request: Request) -> Response {
    let (uri, bytes) = match json_body(&state, request).await {
        Ok(body) => body,
        Err(refused) => return refused.into_response(),
    };
    let Some(report) = serde_json::from_slice::<StageReport>(&bytes)
        .ok()
        .filter(StageReport::valid)
    else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let core = state.core.lock().await;
    if !authorized(&core, &uri) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if *state.stop.borrow() || state.stage.try_send(report).is_err() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    StatusCode::NO_CONTENT.into_response()
}
