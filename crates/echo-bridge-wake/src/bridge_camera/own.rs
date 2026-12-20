//! The agent's Port OS snapshot of the Echo's own endpoint, served on the device.
//!
//! A `control` call naming `snapshot/get-snapshot` and this Echo's paired
//! endpoint id is answered by the same [`Camera`] the endpoint handler uses,
//! in the shape Port OS relays a snapshot: the structured body as text and the
//! JPEG as one `image` block. Anything else, including a `query` target, goes
//! to Port OS unchanged. The frame is never traced: only its size and outcome.
use super::Camera;
use crate::bridge_trace::Trace;
use crate::media::{MediaFiles, MediaPath};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use echo_agent_api::ToolResult;
use echo_contracts::endpoint::{CAPABILITY_PREFIX, GetSnapshot, SnapshotReply, VERSION};
use serde_json::{Value, json};
use std::time::{Duration, SystemTime};
use tokio::{sync::watch, time::Instant};

/// The Port OS tool that sends a device message.
const CONTROL: &str = "control";
const INTERFACE: &str = "snapshot";
const MESSAGE: &str = "get-snapshot";
/// The voice hands every request to look to the runner, which holds the camera.
const VOICE_GUIDANCE: &str = "This device has a camera the background agent can look through. When the user asks \
     you to look or see, such as what do you see, what am I holding, how do I look, or read this, delegate it with \
     the user's exact words and wait for its result. Never say you can't see.";
/// Replaces `VOICE_GUIDANCE` while the realtime call receives the camera's view
/// itself: the voice answers the user's question, and uses the view only when
/// the question is about what is in view, at once and without a hand-off. The
/// runner sees the same frame and takes no photo of its own (owner, 2026-12-08),
/// so a look is never delegated.
const VISION_GUIDANCE: &str = "During this call the camera's view arrives as images labelled as context, a new one \
     every second. They are background, not requests: answer what the user actually said, and never describe the \
     scene unless asked. Use the newest image only when the question is about what is in view or clearly needs it, \
     such as what do you see, what am I holding, how many fingers am I holding up or how do I look; then answer from \
     it yourself, directly and at once. Never delegate a look: the background agent sees only the same image. \
     Delegate with the user's exact words only when they also ask for an action. Never say you can't see.";
/// The runner's line while the call streams the camera's view: each hand-off
/// carries the view's newest frame (`bridge_vision`), and the runner takes no
/// snapshot of this device during the call (owner, 2026-12-08).
const HANDOFF_FRAME: &str = "During this call the camera view streams: each hand-off carries the newest camera \
     frame as an image after its text. To see the user, the room or a hand sign, such as what they hold or how many \
     fingers they show, look at that frame and answer from it. Never take a snapshot of this device's camera during \
     the call, not even for a fresh photo: the attached frame is already the newest view. If no frame is attached, \
     say in one short sentence that you can't see the camera right now.";
/// How old the running stream's newest frame may be to answer the agent's own
/// snapshot of this device instead of a still capture.
const STREAMED_FRESH: Duration = Duration::from_secs(2);

/// A cloneable view of the endpoint's camera and its paired endpoint id.
#[derive(Clone)]
pub struct OwnCamera {
    camera: Camera,
    endpoint: watch::Receiver<Option<String>>,
    media: Option<MediaFiles>,
    /// The call's camera view settings, only while it may stream.
    vision: Option<echo_config::VisionConfig>,
    screen_world: Option<std::sync::Arc<crate::bridge_world::Controller>>,
}

impl OwnCamera {
    #[must_use]
    pub fn new(camera: Camera, endpoint: watch::Receiver<Option<String>>) -> Self {
        Self {
            camera,
            endpoint,
            media: None,
            vision: None,
            screen_world: None,
        }
    }

    #[must_use]
    pub fn with_media(mut self, media: MediaFiles) -> Self {
        self.media = Some(media);
        self
    }

    #[must_use]
    pub fn with_screen_world(mut self, world: std::sync::Arc<crate::bridge_world::Controller>) -> Self {
        self.screen_world = Some(world);
        self
    }

    /// Stream the camera into the realtime call when `[vision] stream` is on
    /// and the call may take images (`allowed`).
    #[must_use]
    pub fn with_vision(mut self, config: &echo_config::VisionConfig, allowed: bool) -> Self {
        self.vision = (config.stream && allowed && self.camera.source.is_some()).then(|| config.clone());
        self
    }

    /// The camera's stream and the call's view settings, when vision is on.
    #[must_use]
    pub fn vision(
        &self,
    ) -> Option<(
        std::sync::Arc<dyn super::stream::FrameSource>,
        echo_config::VisionConfig,
    )> {
        Some((std::sync::Arc::new(self.camera.clone()), self.vision.clone()?))
    }

    #[must_use]
    pub fn presence_source(&self) -> Option<std::sync::Arc<dyn super::stream::FrameSource>> {
        self.camera.source.as_ref()?;
        Some(std::sync::Arc::new(self.camera.clone()))
    }

    /// The target and payload of a call this device serves itself, or `None`
    /// to forward it. Only an `id` target waiting for its result is served.
    #[must_use]
    pub fn admits<'a>(&self, name: &str, args: &'a Value) -> Option<(&'a str, Value)> {
        if name != CONTROL || args.get("query").is_some() || args["waitForResult"] != true {
            return None;
        }
        let own = self.endpoint.borrow().clone()?;
        let (id, message) = (args["id"].as_str()?, args["message"].as_str()?);
        // `get-snapshot` has no required field, so an absent payload is empty.
        let payload = match args.get("payload") {
            None | Some(Value::Null) => json!({}),
            Some(payload) => payload.clone(),
        };
        (names_endpoint(id, &own) && names_snapshot(message)).then_some((id, payload))
    }

    /// The runner and voice lines that tell the agent this device is its
    /// own Port OS endpoint and how to look through its camera, or `None`
    /// while it is unpaired or has no camera. The id is runtime data: it goes
    /// to the model's instructions only, never to a trace.
    #[must_use]
    pub fn guidance(&self) -> Option<(String, String)> {
        self.camera.source.as_ref()?;
        let vision = self.vision.as_ref().map(|_| VISION_GUIDANCE);
        let Some(own) = self.endpoint.borrow().clone() else {
            return vision.map(|line| (HANDOFF_FRAME.to_owned(), line.to_owned()));
        };
        let id = compact(&own).unwrap_or(own);
        let runner = if vision.is_some() {
            format!(
                "This device is Port OS endpoint {id}. Its camera faces the room in front of the screen. \
                 {HANDOFF_FRAME} For another camera, such as a Ring or a TV, find it with endpoint_query and \
                 snapshot it with control and its own id."
            )
        } else {
            format!(
                "This device is Port OS endpoint {id}. Its camera faces the room in front of the screen. To see what \
                 is in front of you, such as when the user asks what you see, what they are holding, how they look, \
                 or to read something, call control directly with id {id}, message snapshot/get-snapshot, payload \
                 {{\"responseFormat\":\"BASE64\"}}, waitForResult true and a new idempotencyKey, then look at the \
                 returned image and answer from it. Do not look this device up with endpoint_query first: this id is \
                 already the one to use. If the result says the shutter is closed, say the camera is \
                 covered. If it says the Echo is muted, say to unmute it to use the camera. For another camera, \
                 such as a Ring or a TV, find it with endpoint_query and snapshot it the \
                 same way with its own id."
            )
        };
        let voice = vision.unwrap_or(VOICE_GUIDANCE).to_owned();
        Some((runner, voice))
    }

    /// While a call streams the camera, the stream's newest frame, under
    /// `STREAMED_FRESH` old, answers the agent's own snapshot at once instead
    /// of a still capture, as long as the shutter is still open. The frame is
    /// never traced: only its size and age.
    fn streamed(&self, payload: &Value, trace: Option<&Trace>) -> Option<(SnapshotReply, i64)> {
        if self.camera.mute.refuses() {
            return None;
        }
        let (frame, age) = self.camera.streamed.fresh(STREAMED_FRESH)?;
        let source = self.camera.source.as_ref()?;
        let request = payload.is_object() && serde_json::from_value::<GetSnapshot>(payload.clone()).is_ok();
        if !request || source.shutter_now() != super::Shutter::Open {
            return None;
        }
        let sample = super::Sample {
            jpeg: frame.jpeg.clone(),
            width: frame.width,
            height: frame.height,
            sampled_at: frame.sampled_at,
            capture: None,
        };
        let (snapshot, sampled_at_ms) = sample.encode().ok()?;
        if let Some(trace) = trace {
            let age_ms = u64::try_from(age.as_millis()).unwrap_or(u64::MAX);
            let fields = json!({"width": frame.width, "height": frame.height, "jpeg_bytes": frame.jpeg.len(),
                "seq": frame.seq, "age_ms": age_ms});
            let _ = trace.clone().record("endpoint.snapshot_streamed", None, fields);
        }
        Some((snapshot, sampled_at_ms))
    }

    /// Capture under the endpoint camera's rules and answer as Port OS would.
    pub async fn serve(&self, target: &str, payload: Value, trace: Option<&Trace>) -> ToolResult {
        if super::MediaFence::new(trace).is_err() {
            return refused("CAMERA_BUSY");
        }
        if let Some((snapshot, sampled_at_ms)) = self.streamed(&payload, trace) {
            return self.answer(target, snapshot, sampled_at_ms, trace).await;
        }
        let received = Instant::now();
        let captured = self
            .camera
            .reply(payload, received, trace, |snapshot, sampled_at_ms| {
                (snapshot, sampled_at_ms)
            })
            .await;
        let (code, size) = match &captured {
            Ok((snapshot, _)) => ("OK", Some((snapshot.width, snapshot.height, decoded(&snapshot.data)))),
            Err(reply) => (reply.code(), None),
        };
        if let Some(trace) = trace {
            let duration_ms = u64::try_from(received.elapsed().as_millis()).unwrap_or(u64::MAX);
            let _ = trace.clone().record(
                "endpoint.snapshot_local",
                None,
                json!({"code": code, "width": size.map(|s| s.0), "height": size.map(|s| s.1),
                    "jpeg_bytes": size.map(|s| s.2), "duration_ms": duration_ms}),
            );
        }
        match captured {
            Ok((snapshot, sampled_at_ms)) => self.answer(target, snapshot, sampled_at_ms, trace).await,
            Err(reply) => refused(reply.code()),
        }
    }

    async fn answer(
        &self,
        target: &str,
        snapshot: SnapshotReply,
        sampled_at_ms: i64,
        trace: Option<&Trace>,
    ) -> ToolResult {
        let time = u64::try_from(sampled_at_ms)
            .ok()
            .and_then(|ms| SystemTime::UNIX_EPOCH.checked_add(Duration::from_millis(ms)))
            .and_then(|at| Some((at, echo_bridge_core::utc::endpoint_timestamp(at).ok()?)));
        let Some((at, time_of_sample)) = time else {
            return refused("CAMERA_ERROR");
        };
        let (snapshot, saved) = if let Some(media) = self.media.clone() {
            let result = tokio::task::spawn_blocking(move || {
                let jpeg = STANDARD.decode(&snapshot.data).ok()?;
                let saved = media.save_photo(&jpeg, at).ok()?;
                Some((snapshot, saved))
            })
            .await;
            let Ok(Some((snapshot, saved))) = result else {
                return refused("CAMERA_ERROR");
            };
            super::note(trace, "media.saved", json!({"kind":"photo"}));
            (snapshot, Some(saved))
        } else {
            (snapshot, None)
        };
        answer(target, &snapshot, &time_of_sample, saved.as_ref())
    }
}

impl echo_screen_server::media::LatestFrame for OwnCamera {
    fn latest(&self) -> Option<Vec<u8>> {
        if self
            .screen_world
            .as_ref()
            .is_some_and(|world| world.camera_epoch().is_none())
        {
            return None;
        }
        if self.camera.mute.refuses() {
            return None;
        }
        let frame = self.camera.streamed.newest(STREAMED_FRESH)?;
        let source = self.camera.source.as_ref()?;
        (source.shutter_now() == super::Shutter::Open).then(|| frame.jpeg.clone())
    }
}

/// The camera self-check on the paired screen route: refused while the bridge
/// is parked, as the newest-frame read is; the report holds no pixels.
impl echo_screen_server::CameraCheck for OwnCamera {
    fn check(&self) -> echo_screen_server::CheckFuture<'_> {
        Box::pin(async move {
            let parked = self
                .screen_world
                .as_ref()
                .is_some_and(|world| world.camera_epoch().is_none());
            serde_json::to_value(self.camera.check(parked).await).unwrap_or(Value::Null)
        })
    }
}

/// The compact (`me/ep/<base64url UUID>`) or full form of the paired id.
fn names_endpoint(id: &str, own: &str) -> bool {
    id == own || (id.starts_with("me/ep/") && compact(own).is_some_and(|compact| compact == id))
}

/// The compact form of a full, canonical lower-case paired id.
fn compact(own: &str) -> Option<String> {
    let mut segments = own.split('/');
    let full = (
        segments.next(),
        segments.next(),
        segments.next(),
        segments.next(),
        segments.next(),
    );
    let (Some("port1"), Some("principals"), Some(_), Some("endpoints"), Some(uuid)) = full else {
        return None;
    };
    if segments.next().is_some() {
        return None;
    }
    uuid_bytes(uuid).map(|bytes| format!("me/ep/{}", URL_SAFE_NO_PAD.encode(bytes)))
}

/// The canonical lower-case UUID text as 16 bytes.
fn uuid_bytes(text: &str) -> Option<[u8; 16]> {
    let groups: Vec<&str> = text.split('-').collect();
    let lengths: Vec<usize> = groups.iter().map(|group| group.len()).collect();
    if lengths != [8, 4, 4, 4, 12] {
        return None;
    }
    let digits = groups.concat();
    if digits.bytes().any(|byte| !matches!(byte, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut bytes = [0_u8; 16];
    for (byte, pair) in bytes.iter_mut().zip(digits.as_bytes().chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(bytes)
}

/// `snapshot/get-snapshot`, its zero-owner compact or full reference, with
/// no version or the endpoint's declared `@1.0`.
fn names_snapshot(message: &str) -> bool {
    let reference = match message.split_once('@') {
        None => message,
        Some((reference, version)) if version == VERSION => reference,
        Some(_) => return false,
    };
    let compact = format!("{INTERFACE}/{MESSAGE}");
    let zero = format!("0/ci/{INTERFACE}/messages/{MESSAGE}");
    let full = format!("{CAPABILITY_PREFIX}{INTERFACE}/messages/{MESSAGE}");
    [compact, zero, full].iter().any(|form| form == reference)
}

fn decoded(base64: &str) -> usize {
    let padding = base64.bytes().rev().take_while(|byte| *byte == b'=').count();
    (base64.len() / 4 * 3).saturating_sub(padding)
}

/// The body Port OS relays for a snapshot, with the image moved to its own block.
fn answer(target: &str, snapshot: &SnapshotReply, time_of_sample: &str, saved: Option<&MediaPath>) -> ToolResult {
    let image = json!({"mimeType":"image/jpeg","byteLength":decoded(&snapshot.data),
        "width":snapshot.width,"height":snapshot.height});
    let mut receipt = json!({"image":image,"timeOfSample":time_of_sample});
    if let Some(saved) = saved {
        receipt["path"] = json!(saved.file);
        receipt["url"] = json!(saved.url);
    }
    let body = json!({"status":"SUCCEEDED","results":[{"targetId":target,"status":"SUCCEEDED","message":{
        "header":{"namespace":format!("{CAPABILITY_PREFIX}{INTERFACE}"),"version":VERSION,"name":"get-snapshot-response"},
        "body":receipt}}]});
    ToolResult {
        content: json!([{"type":"text","text":body.to_string()},
            {"type":"image","data":snapshot.data,"mimeType":"image/jpeg"}]),
        is_error: false,
    }
}

/// The Port OS error the echo-show plugin maps this reason code to.
fn refused(code: &'static str) -> ToolResult {
    let (family, kind, message) = match code {
        "SHUTTERED" => (
            "ENDPOINT_STATE_CONFLICT",
            "NOT_SUPPORTED_IN_CURRENT_MODE",
            "The Echo's camera shutter is closed.",
        ),
        super::MUTED => (
            "ENDPOINT_STATE_CONFLICT",
            "NOT_SUPPORTED_IN_CURRENT_MODE",
            "The Echo is muted; unmute it to use the camera.",
        ),
        "CAMERA_BUSY" => ("ENDPOINT_STATE_CONFLICT", "ENDPOINT_BUSY", "The Echo's camera is busy."),
        "TIMEOUT" => (
            "PROVIDER_TIMEOUT",
            "PROVIDER_TIMEOUT",
            "The Echo's camera did not answer in time.",
        ),
        "INVALID_REQUEST" => ("REQUEST_INVALID", "INVALID_VALUE", "The snapshot payload is invalid."),
        "NOT_SUPPORTED" => ("REQUEST_INVALID", "INVALID_DIRECTIVE", "This Echo has no camera."),
        _ => (
            "PROVIDER_BAD_RESPONSE",
            "PROVIDER_INTERNAL_ERROR",
            "The Echo's camera failed.",
        ),
    };
    let mut details = json!({"providerCode": code});
    if family == "ENDPOINT_STATE_CONFLICT" && kind == "NOT_SUPPORTED_IN_CURRENT_MODE" {
        details["currentMode"] = code.into();
    }
    let error = json!({"family":family,"code":kind,"message":message,"details":details});
    ToolResult {
        content: json!([{"type":"text","text":error.to_string()}]),
        is_error: true,
    }
}

#[cfg(any(test, feature = "fake"))]
#[path = "own_fixture.rs"]
pub mod fixture;
#[cfg(test)]
#[path = "own_tests.rs"]
mod tests;
