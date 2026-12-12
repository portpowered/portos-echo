//! T1: vision reads the camera's frame bus that a snapshot shares, with in-memory camera
//! observations.
use super::{camera_view, run, speech_scope};
use crate::bridge_endpoint::{
    camera_stream::{FrameBus, FrameRequest},
    own_tests::{COMPACT, FRAME, FULL, JPEG, own_camera},
};
use echo_media::{EventChannel, EventFuture};
use serde_json::{Value, json};
use std::{
    io::{Write, stdout},
    sync::{Arc, Mutex},
    time::Duration,
};

const SLOW: Duration = Duration::from_secs(1);
const FRESH: Duration = Duration::from_secs(2);
const REQUEST: FrameRequest = FrameRequest {
    interval: SLOW,
    max_bytes: 48_912,
    max_duration: Duration::from_secs(3_600),
    look: false,
    look_hz: None,
    frames: true,
};

struct Events {
    sent: tokio::sync::mpsc::UnboundedSender<String>,
    hold: Mutex<Option<HoldSend>>,
}

struct HoldSend {
    started: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
    done: tokio::sync::oneshot::Sender<()>,
}

impl EventChannel for Events {
    fn max_message(&self) -> usize {
        65_536
    }

    fn send_event(&self, event: String) -> EventFuture {
        let sent = self.sent.clone();
        let hold = self.hold.lock().unwrap().take();
        Box::pin(async move {
            if let Some(hold) = hold {
                hold.started.send(()).unwrap();
                hold.release.await.unwrap();
                let queued = sent.send(event).is_ok();
                drop(hold.done);
                return Ok(queued);
            }
            Ok(sent.send(event).is_ok())
        })
    }
}

#[tokio::test(start_paused = true)]
async fn vision_uses_bus() {
    let (own, camera) = own_camera(Some(FULL));
    let config = echo_config::VisionConfig {
        stream: true,
        ..echo_config::VisionConfig::default()
    };
    let own = own.with_vision(&config, true);
    let (sender, mut sent) = tokio::sync::mpsc::unbounded_channel();
    let events = Arc::new(Events {
        sent: sender,
        hold: Mutex::default(),
    });
    speech_scope(async {
        run(true);
        let view = camera_view(Some(&own), Some(events.clone()), None).unwrap();
        let bus = FrameBus::new(own.vision().unwrap().0, REQUEST);
        let mut second = bus.subscribe(SLOW).unwrap();
        camera.frame(7, &JPEG);
        assert_eq!(second.recv().await.unwrap().seq, 7);
        let event: Value = serde_json::from_str(&sent.recv().await.unwrap()).unwrap();
        assert_eq!(event["item"]["id"], "vis_7");
        assert_eq!(
            event["item"]["content"][1]["image_url"],
            format!("data:image/jpeg;base64,{FRAME}")
        );

        let snapshot = own.serve(COMPACT, json!({}), None).await;
        assert!(!snapshot.is_error);
        assert_eq!(
            snapshot.content[1],
            json!({"type":"image","data":FRAME,"mimeType":"image/jpeg"})
        );
        assert_eq!(*camera.requests.lock().unwrap(), [REQUEST]);
        assert_eq!(camera.captures(), 0);

        let (started, ready) = tokio::sync::oneshot::channel();
        let (release_send, release) = tokio::sync::oneshot::channel();
        let (done, settled) = tokio::sync::oneshot::channel();
        *events.hold.lock().unwrap() = Some(HoldSend { started, release, done });
        drop(events);
        camera.frame(8, &[0xFF, 0xD8, 8, 0xD9]);
        ready.await.unwrap();
        camera.close();
        assert_eq!(second.recv().await, None);
        assert_eq!(bus.newest(FRESH), None);
        let _ = release_send.send(());
        assert!(settled.await.is_err());
        view.finish().await;
        assert_eq!(
            sent.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)
        );
        assert_eq!(camera.requests.lock().unwrap().len(), 1);
        assert_eq!(camera.stops(), 1);
    })
    .await;
    writeln!(
        stdout(),
        "starts=1 stops=1 second=7 vision=vis_7 snapshot and vision JPEG=fixture (4 bytes) stills=0 post-shutter=None"
    )
    .unwrap();
}
