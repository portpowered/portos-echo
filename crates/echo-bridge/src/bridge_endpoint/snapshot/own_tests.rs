//! T3 cases for the agent's snapshot of this Echo, served by its own camera.
use super::*;
use crate::bridge_endpoint::snapshot::{
    CameraSource, CaptureError, CaptureFuture, Sample, Shutter,
    stream::{Frame, FrameBus, FrameRequest, FrameUpdate, RawStream, push_frame},
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

/// A synthetic paired endpoint id, its compact form and another endpoint.
pub(crate) const FULL: &str = "port1/principals/p-synthetic/endpoints/0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
pub(crate) const COMPACT: &str = "me/ep/Dx4tPEtaaXiHlqW0w9Lh8A";
pub(crate) const OTHER: &str = "me/ep/AAAAAAAAAAAAAAAAAAAAAA";
/// The fake camera's four-byte JPEG, and the same bytes in base64.
pub(crate) const JPEG: [u8; 4] = [0xFF, 0xD8, 0xFF, 0xD9];
pub(crate) const FRAME: &str = "/9j/2Q==";

/// A camera with a shutter and a capture count; it never holds a real frame.
pub(crate) struct FakeCamera {
    shutter: watch::Sender<Shutter>,
    captures: AtomicUsize,
    /// The running stream's frame sender and the requests it was started with.
    stream: Mutex<Option<watch::Sender<FrameUpdate>>>,
    pub(crate) requests: Mutex<Vec<FrameRequest>>,
    stops: Arc<AtomicUsize>,
    /// Whether the app's camera session is attached.
    attached: AtomicBool,
}

struct Stop(Arc<AtomicUsize>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

impl FakeCamera {
    pub(crate) fn close(&self) {
        self.shutter.send_replace(Shutter::Closed);
    }

    pub(crate) fn captures(&self) -> usize {
        self.captures.load(Ordering::SeqCst)
    }

    /// The app's next stream frame: `jpeg` at 640x480.
    pub(crate) fn frame(&self, seq: u64, jpeg: &[u8]) {
        let frame = Frame {
            seq,
            jpeg: jpeg.to_vec(),
            width: 640,
            height: 480,
            sampled_at: crate::bridge_time::now(),
        };
        if let Some(stream) = self.stream.lock().unwrap().as_ref() {
            push_frame(stream, frame);
        }
    }

    /// How many streams the bridge has stopped.
    pub(crate) fn stops(&self) -> usize {
        self.stops.load(Ordering::SeqCst)
    }

    /// The app's camera session detaches (`false`), which ends its stream as
    /// the exchange does, or attaches again.
    pub(crate) fn attach(&self, attached: bool) {
        self.attached.store(attached, Ordering::SeqCst);
        if !attached {
            self.stream.lock().unwrap().take();
        }
    }
}

impl CameraSource for FakeCamera {
    fn available(&self) -> bool {
        self.attached.load(Ordering::SeqCst)
    }

    fn shutter(&self) -> watch::Receiver<Shutter> {
        self.shutter.subscribe()
    }

    fn shutter_now(&self) -> Shutter {
        *self.shutter.borrow()
    }

    fn stream(&self, request: FrameRequest) -> Result<RawStream, CaptureError> {
        self.requests.lock().unwrap().push(request);
        let (frames, frames_rx) = watch::channel((0, None));
        let (ended, ended_rx) = watch::channel(None);
        *self.stream.lock().unwrap() = Some(frames);
        Ok(RawStream {
            frames: frames_rx,
            ended: ended_rx,
            guard: Box::new((Stop(self.stops.clone()), ended)),
        })
    }

    fn capture(&self, _deadline: Instant) -> CaptureFuture<'_> {
        self.captures.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Ok(Sample {
                jpeg: JPEG.to_vec(),
                width: 2,
                height: 1,
                sampled_at: crate::bridge_time::now(),
                capture: None,
            })
        })
    }
}

/// The agent's view of a fake camera on an endpoint paired as `endpoint`.
pub(crate) fn own_camera(endpoint: Option<&str>) -> (OwnCamera, Arc<FakeCamera>) {
    let source = Arc::new(FakeCamera {
        shutter: watch::channel(Shutter::Open).0,
        captures: AtomicUsize::new(0),
        stream: Mutex::default(),
        requests: Mutex::default(),
        stops: Arc::default(),
        attached: AtomicBool::new(true),
    });
    let camera = Camera {
        source: Some(source.clone()),
        ..Camera::default()
    };
    let (_, paired) = watch::channel(endpoint.map(str::to_owned));
    (OwnCamera::new(camera, paired), source)
}

fn snapshot(id: &str, message: &str) -> Value {
    json!({"id": id, "message": message, "payload": {}, "waitForResult": true})
}

#[test]
fn own_snapshot_names_only_this_endpoint_and_the_snapshot_message() {
    for id in [FULL, COMPACT] {
        assert!(names_endpoint(id, FULL), "{id}");
    }
    let other_full = FULL.replace("0f1e", "1f1e");
    for id in [
        OTHER,
        "me/ep/Dx4tPEtaaXiHlqW0w9Lh8Ax",
        "me/ep/",
        other_full.as_str(),
        "",
    ] {
        assert!(!names_endpoint(id, FULL), "{id}");
    }
    // A compact id names only a full, canonical lower-case paired id.
    assert!(!names_endpoint(COMPACT, &FULL.to_uppercase()));
    assert!(!names_endpoint(COMPACT, &format!("{FULL}/x")));
    assert!(!names_endpoint(COMPACT, "me/ep/Dx4tPEtaaXiHlqW0w9Lh8A/x"));
    let forms = [
        "snapshot/get-snapshot",
        "0/ci/snapshot/messages/get-snapshot",
        "port1/systems/zero/capability-interfaces/snapshot/messages/get-snapshot",
    ];
    for form in forms {
        assert!(names_snapshot(form), "{form}");
        assert!(names_snapshot(&format!("{form}@1.0")), "{form}");
        assert!(!names_snapshot(&format!("{form}@2.0")), "{form}");
    }
    for message in [
        "snapshot/get-snapshot-response",
        "camera/get-snapshot",
        "get-snapshot",
        "",
    ] {
        assert!(!names_snapshot(message), "{message}");
    }
}

#[test]
fn own_snapshot_admits_only_a_waiting_id_target() {
    let (own, _) = own_camera(Some(FULL));
    let message = "snapshot/get-snapshot@1.0";
    let admitted = snapshot(COMPACT, message);
    assert_eq!(own.admits(CONTROL, &admitted), Some((COMPACT, json!({}))));
    let bare = json!({"id": FULL, "message": message, "waitForResult": true});
    assert_eq!(own.admits(CONTROL, &bare), Some((FULL, json!({}))));
    let format =
        json!({"id": FULL, "message": message, "payload": {"responseFormat": "BASE64"}, "waitForResult": true});
    assert_eq!(
        own.admits(CONTROL, &format),
        Some((FULL, json!({"responseFormat": "BASE64"})))
    );
    let mut query = snapshot(COMPACT, message);
    query["query"] = json!({"capability": "snapshot"});
    let mut detached = snapshot(COMPACT, message);
    detached["waitForResult"] = json!(false);
    let mut unset = snapshot(COMPACT, message);
    unset.as_object_mut().unwrap().remove("waitForResult");
    for args in [
        query,
        detached,
        unset,
        snapshot(OTHER, message),
        snapshot(COMPACT, "camera/get-snapshot"),
    ] {
        assert_eq!(own.admits(CONTROL, &args), None, "{args}");
    }
    assert_eq!(own.admits("endpoint_query", &admitted), None);
    let (unpaired, _) = own_camera(None);
    assert_eq!(unpaired.admits(CONTROL, &admitted), None);
}

#[tokio::test]
async fn t3_own_snapshot_answers_as_portos_relays_it_and_traces_only_its_size() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("trace");
    let trace = Trace::open(&path, "api_key").unwrap();
    let (own, camera) = own_camera(Some(FULL));
    let result = own.serve(COMPACT, json!({}), Some(&trace)).await;
    assert!(!result.is_error);
    assert_eq!(camera.captures(), 1);
    let blocks = result.content.as_array().unwrap();
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[1], json!({"type":"image","data":FRAME,"mimeType":"image/jpeg"}));
    assert_eq!(blocks[0]["type"], "text");
    let mut body: Value = serde_json::from_str(blocks[0]["text"].as_str().unwrap()).unwrap();
    let message = &mut body["results"][0]["message"];
    assert!(
        message["body"]["timeOfSample"]
            .as_str()
            .is_some_and(|time| !time.is_empty())
    );
    message["body"]["timeOfSample"] = json!("sampled");
    assert_eq!(
        body,
        json!({"status":"SUCCEEDED","results":[{"targetId":COMPACT,"status":"SUCCEEDED","message":{
            "header":{"namespace":"port1/systems/zero/capability-interfaces/snapshot","version":"1.0",
                "name":"get-snapshot-response"},
            "body":{"image":{"mimeType":"image/jpeg","byteLength":4,"width":2,"height":1},
                "timeOfSample":"sampled"}}}]})
    );
    let raw = std::fs::read_to_string(&path).unwrap();
    assert!(!raw.contains(FRAME));
    let mut rows: Vec<Value> = raw.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    for row in &mut rows {
        row["elapsed_ms"] = json!(0);
    }
    rows[1]["duration_ms"] = json!(0);
    assert_eq!(
        rows,
        [
            json!({"event":"endpoint.snapshot_capture","width":2,"height":1,"jpeg_bytes":4,"capture":null,
                "elapsed_ms":0,"provider_auth_mode":"api_key"}),
            json!({"event":"endpoint.snapshot_local","code":"OK","width":2,"height":1,"jpeg_bytes":4,
                "duration_ms":0,"elapsed_ms":0,"provider_auth_mode":"api_key"})
        ]
    );
}

#[tokio::test]
async fn t3_own_snapshot_with_the_shutter_closed_is_the_portos_refusal_without_a_capture() {
    let (own, camera) = own_camera(Some(FULL));
    camera.close();
    let result = own.serve(FULL, json!({}), None).await;
    assert!(result.is_error);
    assert_eq!(camera.captures(), 0);
    let error: Value = serde_json::from_str(result.content[0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        error,
        json!({"family":"ENDPOINT_STATE_CONFLICT","code":"NOT_SUPPORTED_IN_CURRENT_MODE",
            "message":"The Echo's camera shutter is closed.",
            "details":{"providerCode":"SHUTTERED","currentMode":"SHUTTERED"}})
    );
    let invalid = own.serve(FULL, json!([]), None).await;
    assert!(invalid.is_error);
    assert!(
        invalid.content[0]["text"]
            .as_str()
            .unwrap()
            .contains("\"INVALID_VALUE\"")
    );
}

#[test]
fn own_endpoint_guidance_names_the_compact_id_only_while_paired_with_a_camera() {
    assert_eq!(compact(FULL).as_deref(), Some(COMPACT));
    let (upper, longer) = (FULL.to_uppercase(), format!("{FULL}/x"));
    for id in [COMPACT, "", upper.as_str(), longer.as_str()] {
        assert_eq!(compact(id), None, "{id}");
    }
    let (own, _) = own_camera(Some(FULL));
    let (runner, voice) = own.guidance().unwrap();
    assert!(runner.starts_with(&format!(
        "This device is Port OS endpoint {COMPACT}. Its camera faces the room"
    )));
    assert!(runner.contains(&format!(
        "call control directly with id {COMPACT}, message snapshot/get-snapshot, payload \
         {{\"responseFormat\":\"BASE64\"}}, waitForResult true and a new idempotencyKey"
    )));
    // The device evidence: lookups of itself cost 5 to 9 s a turn.
    assert!(runner.contains("Do not look this device up with endpoint_query first"));
    assert!(runner.contains("If the result says the shutter is closed, say the camera is covered."));
    assert!(runner.contains("find it with endpoint_query and snapshot it the same way"));
    // The principal in the full id stays out of the instructions.
    assert!(!runner.contains("p-synthetic") && !voice.contains("me/ep/"));
    assert_eq!(voice, format!("{VOICE_GUIDANCE} {SELF_VIEW_VOICE}"));
    // The advertised call is the one this device serves itself.
    let call = json!({"id": COMPACT, "message": "snapshot/get-snapshot",
        "payload": {"responseFormat": "BASE64"}, "waitForResult": true, "idempotencyKey": "k-1"});
    assert_eq!(
        own.admits(CONTROL, &call),
        Some((COMPACT, json!({"responseFormat": "BASE64"})))
    );
    let (unpaired, _) = own_camera(None);
    assert_eq!(unpaired.guidance(), None);
    let (_, paired) = watch::channel(Some(FULL.to_owned()));
    assert_eq!(OwnCamera::new(Camera::default(), paired).guidance(), None);
}

fn viewed(own: OwnCamera) -> OwnCamera {
    let stream = echo_config::VisionConfig {
        stream: true,
        ..echo_config::VisionConfig::default()
    };
    own.with_vision(&stream, true)
}

/// While the call streams its view, each hand-off carries the newest frame,
/// and the runner never snapshots this device itself (owner, 2026-12-08: "it
/// still keeps checking the camera, it shouldn't do that").
#[test]
fn own_endpoint_guidance_points_the_runner_at_the_hand_off_frame_only_with_a_view() {
    let (own, _) = own_camera(Some(FULL));
    let (runner, _) = own.guidance().unwrap();
    assert!(!runner.contains("hand-off carries"));
    let (streaming, voice) = viewed(own).guidance().unwrap();
    assert_eq!(
        streaming,
        format!(
            "This device is Port OS endpoint {COMPACT}. Its camera faces the room in front of the screen. \
             {HANDOFF_FRAME} For another camera, such as a Ring or a TV, find it with endpoint_query and snapshot it \
             with control and its own id. {SELF_VIEW_RUNNER}"
        )
    );
    assert!(
        !streaming.contains("snapshot/get-snapshot"),
        "no call to this camera is offered"
    );
    assert!(HANDOFF_FRAME.contains("each hand-off carries the newest camera frame as an image after its text"));
    assert!(HANDOFF_FRAME.contains("Never take a snapshot of this device's camera during the call"));
    assert_eq!(voice, format!("{VISION_GUIDANCE} {SELF_VIEW_VOICE}"));
    // The device asked the runner "How many fingers am I holding up right now?" and "What do you see?".
    assert!(voice.contains("how many fingers am I holding up"));
    assert!(voice.contains("Never delegate a look: the background agent sees only the same image."));
    let (unpaired, _) = own_camera(None);
    assert_eq!(
        viewed(unpaired).guidance().unwrap().0,
        format!("{HANDOFF_FRAME} {SELF_VIEW_RUNNER}")
    );
}

/// T3: while a call streams the camera, the agent's own snapshot gets the
/// stream's newest frame at once, with no capture; a frame 2 s old, a closed
/// shutter or a stopped stream takes the still capture path again.
#[tokio::test(start_paused = true)]
async fn t3_own_snapshot_during_a_stream_answers_with_the_streamed_frame() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("trace");
    let trace = Trace::open(&path, "api_key").unwrap();
    let (own, camera) = own_camera(Some(FULL));
    let own = viewed(own);
    let request = FrameRequest {
        look: false,
        look_hz: None,
        frames: true,
        interval: Duration::from_secs(1),
        max_bytes: 48_912,
        max_duration: Duration::from_secs(60),
    };
    let bus = FrameBus::new(own.vision().unwrap().0, request);
    let feed = bus.subscribe(request.interval).unwrap();
    camera.frame(9, &JPEG);
    tokio::time::sleep(Duration::from_millis(1)).await;
    let result = own.serve(COMPACT, json!({}), Some(&trace)).await;
    assert!(!result.is_error);
    assert_eq!(
        result.content[1],
        json!({"type":"image","data":FRAME,"mimeType":"image/jpeg"})
    );
    let body: Value = serde_json::from_str(result.content[0]["text"].as_str().unwrap()).unwrap();
    let image = &body["results"][0]["message"]["body"]["image"];
    assert_eq!(
        image,
        &json!({"mimeType":"image/jpeg","byteLength":4,"width":640,"height":480})
    );
    assert_eq!(camera.captures(), 0);
    let row: Value = serde_json::from_str(std::fs::read_to_string(&path).unwrap().lines().next().unwrap()).unwrap();
    assert_eq!(
        (
            &row["event"],
            &row["seq"],
            &row["width"],
            &row["jpeg_bytes"],
            &row["age_ms"]
        ),
        (
            &json!("endpoint.snapshot_streamed"),
            &json!(9),
            &json!(640),
            &json!(4),
            &json!(1)
        )
    );
    tokio::time::sleep(STREAMED_FRESH).await;
    assert!(!own.serve(COMPACT, json!({}), None).await.is_error);
    assert_eq!(camera.captures(), 1, "a stale frame: a still capture");
    camera.frame(10, &JPEG);
    tokio::time::sleep(Duration::from_millis(1)).await;
    assert!(
        own.serve(COMPACT, json!([]), None).await.is_error,
        "an invalid payload is still refused"
    );
    drop(feed);
    tokio::task::yield_now().await;
    assert!(!own.serve(COMPACT, json!({}), None).await.is_error);
    assert_eq!(camera.captures(), 2, "the stream stopped: a still capture");
}

/// Plan Task 13: with vision streaming on or off, both the runner and the
/// voice learn they can put the live camera on the screen, and that what they
/// see is that camera; the rules on looking stay as they were.
#[test]
fn self_view_guidance_reaches_runner_and_voice_with_vision_on_and_off() {
    let (own, _) = own_camera(Some(FULL));
    for own in [own.clone(), viewed(own)] {
        let streams = own.vision().is_some();
        let (runner, voice) = own.guidance().unwrap();
        assert!(runner.ends_with(SELF_VIEW_RUNNER), "{streams}: {runner}");
        assert!(voice.ends_with(SELF_VIEW_VOICE), "{streams}: {voice}");
        assert_eq!(runner.matches("show_self_view").count(), 1);
        assert_eq!(runner.matches("CameraView").count(), 1);
        assert!(!voice.contains("show_self_view"), "the voice has no screen tools");
        for line in [&runner, &voice] {
            assert_eq!(line.matches("answer from the camera view as above.").count(), 1);
        }
        assert_eq!(voice.contains("Never delegate a look"), streams);
        assert!(voice.contains("Never say you can't see."));
    }
}
