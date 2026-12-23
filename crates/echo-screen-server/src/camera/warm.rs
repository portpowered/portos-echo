//! The still camera's characteristics, read by the app ahead of its first still.
//!
//! On a LEGACY HAL (Android 7.1's Camera2 shim over Camera1) the first
//! `CameraManager.getCameraCharacteristics` after cameraserver starts makes it
//! open the HAL as "cameraserver" to read and cache the Camera1 parameters
//! (`CameraService::getLegacyParametersLazy` -> `initializeShimMetadata`). On
//! cronos that took about 1.7 s, inside the first snapshot's budget. The app
//! reads the characteristics when it attaches instead, and only when the bridge
//! names the camera in this reply header.
use axum::http::{HeaderName, HeaderValue};
use std::sync::Arc;

/// The camera the attaching app may read ahead of its first still. Absent
/// while the bridge has bound no gate or its gate refuses, such as a mute that
/// cuts the camera. Unsigned, like `x-echo-camera-still-max-ms`: an older app
/// ignores it, and it starts only a read of static camera facts, never a frame.
pub(super) const HEADER: HeaderName = HeaderName::from_static("x-echo-camera-warm");

/// The longest camera id the app accepts (`CameraDescription.MAX_ID`).
const MAX_ID: usize = 16;

pub(super) type Allows = Arc<dyn Fn() -> bool + Send + Sync>;

#[derive(Clone)]
pub(super) struct Warm {
    camera_id: HeaderValue,
    allows: Allows,
}

impl Warm {
    /// None unless the id is a short plain token, as the app requires.
    pub(super) fn new(camera_id: &str, allows: Allows) -> Option<Self> {
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-');
        if camera_id.is_empty() || camera_id.len() > MAX_ID || !camera_id.chars().all(plain) {
            return None;
        }
        Some(Self {
            camera_id: HeaderValue::from_str(camera_id).ok()?,
            allows,
        })
    }

    /// The header's value for an attach now: the camera id while the gate allows.
    pub(super) fn value(&self) -> Option<HeaderValue> {
        (self.allows)().then(|| self.camera_id.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::super::Camera;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    #[test]
    fn the_attach_names_the_camera_only_while_the_bound_gate_allows() {
        let camera = Camera::default();
        // An unbound bridge (no endpoint runtime yet, or not Android) names none.
        assert_eq!(camera.warm_header(), None);
        let muted = Arc::new(AtomicBool::new(true));
        let gate = muted.clone();
        for refused in ["", "0;x=1", "a b", "12345678901234567", "0\n"] {
            camera.warm_when(refused, Arc::new(|| true));
            assert_eq!(camera.warm_header(), None, "{refused:?}");
        }
        camera.warm_when("0", Arc::new(move || !gate.load(Ordering::SeqCst)));
        assert_eq!(camera.warm_header(), None, "muted");
        muted.store(false, Ordering::SeqCst);
        assert_eq!(camera.warm_header().unwrap(), "0");
        // The first gate stays: a second bind cannot widen it.
        camera.clone().warm_when("1", Arc::new(|| true));
        assert_eq!(camera.warm_header().unwrap(), "0");
        muted.store(true, Ordering::SeqCst);
        assert_eq!(camera.warm_header(), None);
    }
}
