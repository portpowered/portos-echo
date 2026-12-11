//! Our catalog, `urn:portos:echo:a2ui:catalog:v1`, and its renderer functions.

use super::values::{Action, DynamicNumber, DynamicString};
use crate::{Corner, SelfViewSize};
use serde::{Deserialize, Serialize};

/// The renderer functions of our catalog. The bridge sends them with
/// `callRendererFunction` for "next picture", "pause", "scroll down" and the
/// like. A scroll moves the surface by one panel height.
pub const FUNCTIONS: [&str; 6] = [
    "gallery.next",
    "gallery.previous",
    "media.pause",
    "media.play",
    "surface.scrollDown",
    "surface.scrollUp",
];

/// The longest Port OS endpoint reference a `CameraStream` names.
pub const CAMERA_ENDPOINT_MAX: usize = 256;

/// The most pictures one `Gallery` holds.
pub const GALLERY_MAX_IMAGES: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GalleryFit {
    Contain,
    Cover,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GalleryImage {
    /// An HTTPS or supported local picture URL.
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Where the picture was found, shown as a host name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// Full-surface pictures with "n of m", swipe, Next and Back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gallery {
    pub images: Vec<GalleryImage>,
    /// The picture shown, from 0; bind it to the data model to keep it across a replay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<DynamicNumber>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit: Option<GalleryFit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LatLng {
    pub lat: f64,
    pub lng: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MapMarker {
    pub position: LatLng,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TravelMode {
    Drive,
    Walk,
    Bicycle,
    Transit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MapRoute {
    /// An encoded polyline, as the Routes API returns it.
    pub polyline: String,
    pub mode: TravelMode,
}

/// The corner summary, already formatted for display by `maps_route`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteSummary {
    pub duration: String,
    pub distance: String,
    #[serde(rename = "arriveBy")]
    pub arrive_by: String,
    #[serde(rename = "leaveBy", default, skip_serializing_if = "Option::is_none")]
    pub leave_by: Option<String>,
}

/// A Google map with markers, an optional route and its summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Map {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<LatLng>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<MapMarker>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<MapRoute>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<RouteSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VideoProvider {
    Youtube,
}

/// A video from a provider's embed player. Direct files use the basic `Video`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebVideo {
    pub provider: VideoProvider,
    #[serde(rename = "videoId")]
    pub video_id: String,
    /// Seconds from the start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autoplay: Option<bool>,
}

/// A countdown ending at the given Unix time in milliseconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Timer {
    pub label: DynamicString,
    pub ends_at_ms: DynamicNumber,
    /// The action invoked by the stop control.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<Action>,
}

/// A rectangle reserved for the local camera preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraView {
    pub corner: Corner,
    pub size: SelfViewSize,
}

/// A camera's live video: the page opens a receive-only WebRTC stream through
/// the screen server, which signals the camera's Port OS endpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraStream {
    /// A Port OS endpoint reference as `endpoint_query` returns it, never a URL.
    pub endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<DynamicString>,
}
