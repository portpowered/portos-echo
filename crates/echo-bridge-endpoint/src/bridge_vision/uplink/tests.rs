//! T3 cases of a Live API call's camera view: the real frame bus and mute over
//! a fake camera, a fake video track and `oai-events` channel, and paused time.
use super::*;
use crate::{
    bridge_camera::{Camera as Source, Mute, MuteCuts, video::RawVideo},
    bridge_endpoint::{
        camera_stream::{Frame, FrameFeed},
        own_tests::{FakeCamera, JPEG, own_camera},
    },
    bridge_vision::{
        latest,
        vision_tests::{Channel, config, rows},
    },
};
use echo_media::{AccessUnit, Error as MediaError, KeyframeWait, VideoSent};
use serde_json::Value;
use std::sync::{Mutex, atomic::AtomicUsize, atomic::Ordering};
use tokio::{sync::Notify, time::sleep};

/// The call's video track: it keeps each unit's capture time and kind.
struct Track {
    state: Mutex<VideoState>,
    sent: Mutex<Vec<(u128, bool)>>,
    /// What the next send answers instead of a plain success.
    next: Mutex<Option<VideoSent>>,
    stops: AtomicUsize,
    wanted: Arc<Notify>,
}

impl Track {
    fn sent(&self) -> Vec<(u128, bool)> {
        self.sent.lock().unwrap().clone()
    }

    fn stops(&self) -> usize {
        self.stops.load(Ordering::SeqCst)
    }

    fn answer(&self, state: VideoState) {
        *self.state.lock().unwrap() = state;
    }

    fn next(&self, queued: bool, dropped: usize) {
        *self.next.lock().unwrap() = Some(VideoSent { queued, dropped });
    }
}

impl VideoChannel for Track {
    fn state(&self) -> VideoState {
        *self.state.lock().unwrap()
    }

    fn send_unit(&self, unit: AccessUnit) -> Result<VideoSent, MediaError> {
        let next = self.next.lock().unwrap().take();
        let sent = next.unwrap_or(VideoSent {
            queued: true,
            dropped: 0,
        });
        if sent.queued {
            self.sent
                .lock()
                .unwrap()
                .push((unit.captured.as_millis(), unit.keyframe));
        }
        Ok(sent)
    }

    fn stop(&self) {
        self.stops.fetch_add(1, Ordering::SeqCst);
    }

    fn keyframe_wanted(&self) -> KeyframeWait {
        let wanted = self.wanted.clone();
        Box::pin(async move {
            wanted.notified().await;
            true
        })
    }
}

struct Room {
    camera: Arc<FakeCamera>,
    muted: watch::Sender<bool>,
    source: Arc<Source>,
    track: Arc<Track>,
    channel: Arc<Channel>,
    look: watch::Sender<Look>,
    directory: tempfile::TempDir,
}

/// A call in an open run, on an accepted track and a camera app with video.
fn room() -> Room {
    let (_, camera) = own_camera(None);
    camera.offer_video();
    let (muted, observed) = watch::channel(false);
    let mut source = Source::default();
    source.source = Some(camera.clone());
    source.mute = Mute::new(MuteCuts::Camera, observed);
    let track = Track {
        state: Mutex::new(VideoState::Accepted),
        sent: Mutex::default(),
        next: Mutex::default(),
        stops: AtomicUsize::new(0),
        wanted: Arc::default(),
    };
    Room {
        camera,
        muted,
        source: Arc::new(source),
        track: Arc::new(track),
        channel: Channel::new(65_536),
        look: watch::channel(Look::Listening).0,
        directory: tempfile::tempdir().unwrap(),
    }
}

impl Room {
    async fn view(&self) -> Vision {
        self.view_of(self.source.clone()).await
    }

    async fn view_of(&self, source: Arc<dyn FrameSource>) -> Vision {
        let media = CallMedia {
            video: Some(self.track.clone()),
            events: Some(self.channel.clone()),
        };
        let trace = Trace::open(&self.directory.path().join("trace"), "api_key").unwrap();
        let latest = Latest::new(Some(latest::at(self.directory.path())));
        let media = (watch::channel(media).1, self.look.subscribe());
        let view = spawn(source, config(), media, Some(trace), latest);
        pass(1).await;
        view
    }

    async fn unit(&self, seq: u64, keyframe: bool) {
        assert!(self.camera.unit(seq, keyframe, &[0, 0, 0, 1, 0x41]));
        pass(1).await;
    }

    /// What the voice was told, in order.
    fn told(&self) -> Vec<String> {
        let sent = self.channel.sent();
        let texts = sent.iter().enumerate().map(|(index, event)| {
            let mut event: Value = serde_json::from_str(event).unwrap();
            let content = event["content"].take();
            let note = json!({"type": "session.thinking.append", "event_id": format!("camera_{index}"),
                "delegation_id": null, "content": null});
            assert_eq!(event, note);
            content.as_str().unwrap().to_owned()
        });
        texts.collect()
    }

    /// The fields of the trace's rows of one event.
    fn traced(&self, event: &str) -> Vec<Value> {
        let rows = rows(&self.directory.path().join("trace")).into_iter();
        rows.filter(|row| row.0 == event).map(|row| row.1).collect()
    }

    fn picture(&self) -> bool {
        latest::at(self.directory.path()).exists()
    }
}

/// Let `ms` of the paused clock pass; every ready task runs first.
async fn pass(ms: u64) {
    sleep(Duration::from_millis(ms)).await;
}

fn texts(cameras: &[Camera]) -> Vec<&'static str> {
    cameras.iter().map(|camera| camera.text()).collect()
}

#[tokio::test(start_paused = true)]
async fn the_camera_waits_for_the_answer_and_every_gap_ends_with_a_keyframe() {
    let room = room();
    room.track.answer(VideoState::Offered);
    let view = room.view().await;
    pass(5_000).await;
    assert!(room.camera.requests.lock().unwrap().is_empty(), "no camera yet");
    room.track.answer(VideoState::Accepted);
    pass(500).await;
    let request = VideoRequest {
        max_fps: config().video_fps,
        kbps: config().video_kbps,
    };
    assert_eq!(*room.camera.video_requests.lock().unwrap(), [request]);

    room.unit(1, false).await;
    assert_eq!((room.track.sent(), room.camera.video_asks()), (vec![], vec![None]));
    room.unit(2, true).await;
    room.unit(3, false).await;
    // The track refuses one, and what depends on it stays back; one request.
    room.track.next(false, 0);
    room.unit(4, false).await;
    room.unit(5, false).await;
    assert_eq!(room.camera.video_asks(), [None, None]);
    room.unit(6, true).await;
    assert_eq!(room.track.sent(), [(66, true), (99, false), (198, true)]);
    room.track.wanted.notify_one();
    pass(1).await;
    assert_eq!(room.camera.video_asks(), [None, None, None], "the remote asked");

    view.finish().await;
    assert_eq!((room.track.stops(), room.camera.stops()), (1, 1));
    assert!(room.told().is_empty(), "the camera never went off");
    let stopped = &room.traced("vision.video_stopped")[0];
    let counts = ["reason", "units", "keyframes", "bytes", "skipped"].map(|field| stopped[field].clone());
    assert_eq!(json!(counts), json!(["call_ended", 3, 2, 15, 3]));
}

#[tokio::test(start_paused = true)]
async fn nothing_is_sent_after_a_mute_or_a_closed_shutter_and_the_voice_hears_once() {
    let room = room();
    let view = room.view().await;
    room.unit(1, true).await;
    room.camera.frame(1, &JPEG);
    pass(1).await;
    assert!(room.picture());
    // Both units are queued before the mute, which the view reads first.
    assert!(room.camera.unit(2, false, &[2]) && room.camera.unit(3, true, &[3]));
    room.muted.send_replace(true);
    pass(10_000).await;
    assert_eq!((room.track.sent(), room.track.stops()), (vec![(33, true)], 1));
    assert_eq!(room.told(), texts(&[Camera::Muted]));
    assert!(!room.picture(), "no old picture for a hand-off");

    room.muted.send_replace(false);
    pass(2_000).await;
    room.unit(4, false).await;
    assert_eq!(room.told().len(), 1, "back only with its first picture");
    room.unit(5, true).await;
    assert_eq!(room.track.sent(), [(33, true), (165, true)]);
    assert_eq!(room.told(), texts(&[Camera::Muted, Camera::On]));

    assert!(room.camera.unit(6, true, &[6]));
    room.camera.close();
    pass(10_000).await;
    assert_eq!((room.track.sent().len(), room.track.stops()), (2, 2));
    assert_eq!(room.told(), texts(&[Camera::Muted, Camera::On, Camera::Covered]));
    view.finish().await;
    assert_eq!(room.traced("vision.camera_away").len(), 2, "one row per outage");
}

#[tokio::test(start_paused = true)]
async fn a_unit_already_in_hand_is_not_sent_once_the_shutter_closed() {
    let room = room();
    let request = FrameRequest {
        look: false,
        look_hz: None,
        frames: true,
        interval: STILL,
        max_bytes: 48_912,
        max_duration: MAX_STREAM,
    };
    let bus = FrameBus::new(room.source.clone(), request);
    let mut camera = bus
        .subscribe_video(VideoRequest {
            max_fps: 30,
            kbps: 1_000,
        })
        .unwrap();
    assert!(room.camera.unit(1, true, &[1]));
    let unit = camera.recv().await.unwrap();
    let mut film = Film::new(camera, room.track.clone(), None);
    room.camera.close();
    assert!(matches!(film.send(unit), Err(Stop::Camera(StreamEnd::Shuttered))));
    assert!(room.track.sent().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_full_track_lowers_the_rate_and_quiet_spells_raise_it() {
    let room = room();
    let view = room.view().await;
    for seq in 1..=3 {
        room.track.next(true, 2);
        room.unit(seq, true).await;
    }
    assert_eq!(room.camera.video_asks(), [Some(15), Some(5)], "5 is the lowest");
    pass(29_000).await;
    assert_eq!(room.camera.video_asks().len(), 2);
    pass(62_000).await;
    assert_eq!(
        room.camera.video_asks()[2..],
        [Some(15), Some(30)],
        "never above video_fps"
    );
    view.finish().await;
    let steps = room.traced("vision.video_rate");
    assert_eq!(steps[1], json!({"fps": 5, "why": "overflow"}));
    assert_eq!(steps[3], json!({"fps": 30, "why": "quiet"}));
}

#[test]
fn a_configured_rate_between_the_steps_is_the_highest() {
    let now = Instant::now();
    let mut rate = Rate::new(20, now);
    assert_eq!((rate.lower(), rate.higher()), (Some(15), None));
    rate.set(15);
    assert_eq!(rate.higher(), Some(20));
    assert_eq!(Rate::new(4, now).lower(), None);
}

/// The camera, with an app that ends a stream by itself.
struct Expiring {
    camera: Arc<Source>,
    ended: Mutex<Vec<watch::Sender<Option<StreamEnd>>>>,
    /// No JPEG comes, but the feed stays open.
    frames: watch::Sender<Option<Arc<Frame>>>,
}

impl FrameSource for Expiring {
    fn start(&self, request: FrameRequest) -> Result<FrameFeed, StreamEnd> {
        self.camera.start(request)
    }

    fn video_ready(&self) -> Result<(), VideoEnd> {
        self.camera.video_ready()
    }

    fn start_video(&self, request: FrameRequest, video: VideoRequest) -> Result<(FrameFeed, RawVideo), StreamEnd> {
        let (_, raw) = self.camera.start_video(request, video)?;
        let (ended, observed) = watch::channel(None);
        self.ended.lock().unwrap().push(ended);
        Ok((FrameFeed::new(self.frames.subscribe(), observed, None), raw))
    }
}

#[tokio::test(start_paused = true)]
async fn the_longest_stream_starts_again_at_once_and_keeps_its_rate() {
    let room = room();
    let source = Arc::new(Expiring {
        camera: room.source.clone(),
        ended: Mutex::default(),
        frames: watch::channel(None).0,
    });
    let view = room.view_of(source.clone()).await;
    room.track.next(true, 1);
    room.unit(1, true).await;
    source.ended.lock().unwrap()[0].send_replace(Some(StreamEnd::Expired));
    pass(1).await;
    assert_eq!(source.ended.lock().unwrap().len(), 2);
    room.unit(2, true).await;
    assert_eq!((room.track.sent().len(), room.track.stops()), (2, 1));
    assert_eq!(room.camera.video_asks(), [Some(15), Some(15)]);
    assert!(room.told().is_empty(), "no change to hear of");
    view.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_call_without_video_is_told_once_and_keeps_the_picture_for_hand_offs() {
    for (reason, streams) in [
        ("video_rejected", 0),
        ("video_app_too_old", 0),
        ("video_encoder_failed", 1),
    ] {
        let mut room = room();
        match reason {
            "video_rejected" => room.track.answer(VideoState::Rejected),
            "video_app_too_old" => {
                // An app older than the video mode.
                let mut source = Source::default();
                let camera = own_camera(None).1;
                source.source = Some(camera.clone());
                (room.camera, room.source) = (camera, Arc::new(source));
            }
            _ => {}
        }
        let view = room.view().await;
        if streams == 1 {
            room.camera.refuse_video("encoder");
        }
        pass(10_000).await;
        room.camera.frame(1, &JPEG);
        pass(1).await;
        assert!(room.picture(), "{reason}");
        assert_eq!(room.camera.video_requests.lock().unwrap().len(), streams, "{reason}");
        assert!(room.track.sent().is_empty());
        assert_eq!(room.told(), texts(&[Camera::NoVideo]), "{reason}");
        assert_eq!(room.traced("vision.video_unavailable"), [json!({ "reason": reason })]);
        view.finish().await;
        assert!(!room.picture());
    }
}

#[tokio::test(start_paused = true)]
async fn the_camera_rests_between_runs() {
    let room = room();
    let view = room.view().await;
    room.unit(1, true).await;
    assert!(room.camera.unit(2, false, &[2]));
    room.look.send_replace(Look::Idle);
    pass(5_000).await;
    assert_eq!((room.track.sent().len(), room.track.stops()), (1, 1));
    assert_eq!(room.camera.stops(), 1, "the app's camera is off");
    room.look.send_replace(Look::Listening);
    pass(1).await;
    room.unit(3, true).await;
    assert_eq!(room.track.sent().len(), 2);
    assert_eq!(room.told(), texts(&[Camera::Resting, Camera::On]));
    view.finish().await;
}
