//! T3 cases for the agent's snapshot of this Echo, served by its own camera.
use super::*;
use crate::bridge_endpoint::snapshot::{
    CameraSource, CaptureError, CaptureFuture, Sample, Shutter,
    stream::{Frame, FrameRequest, RawStream},
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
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
    stream: Mutex<Option<watch::Sender<Option<Arc<Frame>>>>>,
    pub(crate) requests: Mutex<Vec<FrameRequest>>,
    stops: Arc<AtomicUsize>,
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
            stream.send_replace(Some(Arc::new(frame)));
        }
    }

    /// How many streams the bridge has stopped.
    pub(crate) fn stops(&self) -> usize {
        self.stops.load(Ordering::SeqCst)
    }
}

impl CameraSource for FakeCamera {
    fn shutter(&self) -> watch::Receiver<Shutter> {
        self.shutter.subscribe()
    }

    fn shutter_now(&self) -> Shutter {
        *self.shutter.borrow()
    }

    fn stream(&self, request: FrameRequest) -> Result<RawStream, CaptureError> {
        self.requests.lock().unwrap().push(request);
        let (frames, frames_rx) = watch::channel(None);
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
    assert_eq!(voice, VOICE_GUIDANCE);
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

/// While the call streams its view, each hand-off carries the newest frame:
/// the runner looks at it and takes a snapshot only for a fresh photo.
#[test]
fn own_endpoint_guidance_points_the_runner_at_the_hand_off_frame_only_with_a_view() {
    let (own, _) = own_camera(Some(FULL));
    let (runner, _) = own.guidance().unwrap();
    assert!(!runner.contains("hand-off carries"));
    let stream = echo_config::VisionConfig {
        stream: true,
        ..echo_config::VisionConfig::default()
    };
    let (viewed, _) = own.with_vision(&stream, true).guidance().unwrap();
    assert_eq!(viewed, format!("{runner} {HANDOFF_FRAME}"));
    assert!(HANDOFF_FRAME.contains("a hand-off carries the latest camera frame as an image after its text"));
    assert!(HANDOFF_FRAME.ends_with("snapshot only when the user asks for a fresh photo or no frame is attached."));
}
