use super::*;
use crate::bridge_voice::{MediaEvent, Notice, Source, VoicePort, voice_listen::capture};
use crate::bridge_wake::{Wake, WakeInbox, WakeMode, WakeOrigin, cron};
use serde_json::json;
use std::cell::RefCell;

const WINDOW: Duration = Duration::from_secs(3);

#[tokio::test(start_paused = true)]
async fn wake_loop_listen_portos_text() {
    quiet_loop(WakeOrigin::Portos).await;
}

#[tokio::test(start_paused = true)]
async fn wake_loop_listen_timer() {
    quiet_loop(WakeOrigin::Timer).await;
}

async fn quiet_loop(origin: WakeOrigin) {
    let stops = cron::with_loop_fixture(async |_, timers, voice, port, inbox| {
        let start = admit_text(origin, false).await;
        let mut source = Source::with_controller(200, false, port).unwrap();
        let armed = timers
            .runner_tool(
                "start_loop",
                &json!({"label":"Alarm","every_seconds":5,"prompt":"Synthetic tick"}),
                Some(source.controller.token()),
            )
            .await
            .unwrap()
            .unwrap()
            .content;
        assert_eq!(armed["id"], "w_1");
        let stop = timers
            .client_tools()
            .into_iter()
            .find(|tool| tool.spec()["name"] == "stop_loop")
            .unwrap();
        let link = Link::default();
        let (tx, rx) = mpsc::channel(2);
        let (mut events, mut mic) = (Events(rx), Mic("quiet text start".into()));
        let opened = Cell::new(0);
        start
            .with_loop_listen(Some(WINDOW))
            .scope(async {
                source.controller.microphone_ended();
                assert_eq!(capture::loop_window(&source, &options(None)), None);
                advance(Duration::from_secs(5)).await;
                cron::poll_loop_fixture(&timers, &voice);
                let tick = inbox.take().expect("one due loop tick");
                assert!(matches!(tick.wake.origin, WakeOrigin::Loop));
                source.loop_reply = true;
                {
                    let mut work = pin!(acquire(&link, (&mut events, &mut mic), &mut source, None, &opened));
                    assert_pending(work.as_mut());
                    link.queue_match(&tx);
                    assert!(!work.await);
                }
                assert_eq!(opened.get(), 1);
                assert_spoken_uplink(&mut source);
                let answer = stop
                    .scoped_output(r#"{"id":"w_1"}"#.into(), source.controller.token().clone())
                    .await;
                assert_eq!(answer, r#"{"stopped":["w_1"]}"#);
                assert!(source.retire_expired_loop_capture());
                assert!(!acquire(&link, (&mut events, &mut mic), &mut source, None, &opened).await);
                advance(Duration::from_secs(5)).await;
                cron::poll_loop_fixture(&timers, &voice);
                assert!(inbox.take().is_none());
                assert!(link.0.lock().unwrap().request.is_none());
                assert_eq!(opened.get(), 1);
            })
            .await;
    })
    .await;
    assert_eq!(stops, [("w_1".into(), "voice".into())]);
}

#[tokio::test(start_paused = true)]
async fn wake_loop_listen_window_and_stale_response() {
    for base in [None, Some(WINDOW)] {
        let start = admit_text(WakeOrigin::Portos, base.is_some()).await;
        start
            .with_loop_listen(Some(WINDOW))
            .scope(async {
                let world = crate::bridge_world::Controller::new();
                let mut source =
                    crate::bridge_world::scope(world.clone(), None, async { Source::new(200, false).unwrap() }).await;
                let session = world.loop_session(source.controller.token()).unwrap();
                assert!(world.set_loop_hold(session, Some(Instant::now() + Duration::from_secs(30))));
                source.controller.microphone_ended();
                source.loop_reply = true;
                let link = Link::default();
                let (tx, rx) = mpsc::channel(2);
                let (mut events, mut mic) = (Events(rx), Mic("quiet text start".into()));
                let opened = Cell::new(0);
                {
                    let started = Instant::now();
                    let mut work = pin!(acquire(&link, (&mut events, &mut mic), &mut source, base, &opened));
                    assert_pending(work.as_mut());
                    tx.try_send(LinkEvent::RemoteCapture {
                        request_id: "wrong".into(),
                        run: Mic(String::new()),
                    })
                    .unwrap();
                    assert_pending(work.as_mut());
                    advance(Duration::from_millis(1999)).await;
                    let (reservation, deadline) = link.0.lock().unwrap().request.take().unwrap();
                    assert_eq!(deadline, started + Duration::from_secs(2));
                    tx.try_send(LinkEvent::RemoteCapture {
                        request_id: reservation.upgrade().unwrap().to_string(),
                        run: Mic(String::new()),
                    })
                    .unwrap();
                    advance(Duration::from_millis(1)).await;
                    assert!(!work.await);
                }
                assert!(source.controller.microphone_finished());
                assert_eq!(opened.get(), 0);
                if base.is_none() {
                    {
                        let mut work = pin!(acquire(&link, (&mut events, &mut mic), &mut source, base, &opened));
                        assert_pending(work.as_mut());
                        link.queue_match(&tx);
                        assert!(!work.await);
                    }
                    assert_eq!(opened.get(), 1);
                    let uplink = VoiceInput::default();
                    advance(WINDOW.saturating_sub(Duration::from_millis(1))).await;
                    assert!(!source.retire_expired_loop_capture());
                    advance(Duration::from_millis(1)).await;
                    source.capture(Some(spoken_frame()), &uplink).unwrap();
                    assert!(source.controller.microphone_finished());
                    assert!(uplink.0.borrow().is_empty());
                }
            })
            .await;
    }
}

async fn admit_text(origin: WakeOrigin, listen: bool) -> Run {
    let voice = Voice::default();
    voice.observe(&ServeNotice::Ready).unwrap();
    let (_lease, rx) = watch::channel(());
    let inbox = WakeInbox::new(voice.clone(), rx, None);
    let mut reply = pin!(async {
        if matches!(origin, WakeOrigin::Timer) {
            assert!(!listen);
            let _ = inbox
                .post(Wake {
                    origin,
                    text: "Synthetic timer".into(),
                    params: None,
                    speak: true,
                    mode: WakeMode::InjectOrStart,
                    loop_id: None,
                })
                .await;
        } else {
            let _ = inbox
                .portos(
                    StartSession {
                        initial_text: Some("Synthetic alarm".into()),
                        listen,
                        reason: "fixture".into(),
                        context: None,
                        when_active: WhenActive::Deliver,
                    },
                    Instant::now(),
                )
                .await;
        }
    });
    assert_pending(reply.as_mut());
    let start = voice.next_start().await;
    assert_eq!(start.payload.listen, listen);
    let admission = prepare(
        (&Link::default(), &mut Events(mpsc::channel(1).1)),
        (&voice, start),
        &Options {
            silent: || Mic(String::new()),
            buffered: |run, _| run,
            remote_mic: true,
        },
        (&mut false, &mut Gate::new(None)),
        &mut |_| Ok(()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(admission.followup, listen);
    admission.remote.unwrap()
}

fn options(listen_timeout: Option<Duration>) -> crate::bridge_voice::Options {
    crate::bridge_voice::Options {
        listen_timeout,
        session_max: Duration::from_secs(60),
        reply_lead_ms: 200,
        response_deadline: Instant::now() + Duration::from_secs(5),
        played_timeout: Duration::from_secs(1),
        muted: false,
    }
}

async fn acquire(
    link: &Link,
    input: (&mut Events, &mut Mic),
    source: &mut Source,
    base: Option<Duration>,
    opened: &Cell<usize>,
) -> bool {
    let mut effective = options(base);
    let window = capture::loop_window(source, &effective);
    effective.listen_timeout = base.or(window);
    capture::capture_after_reply(link, input, source, &effective, window, pending(), &mut |notice| {
        if matches!(notice, Notice::LoopMicOpened) {
            opened.set(opened.get() + 1);
        }
        Ok(())
    })
    .await
    .unwrap()
}

#[derive(Default)]
struct VoiceInput(RefCell<Vec<echo_media::PcmFrame>>);

impl VoicePort for VoiceInput {
    fn send(&self, frame: echo_media::PcmFrame) -> Result<(), Error> {
        self.0.borrow_mut().push(frame);
        Ok(())
    }
    async fn next(&mut self) -> Result<MediaEvent, Error> {
        pending().await
    }
    fn ready_audio(&mut self) -> impl Future<Output = Result<Option<echo_media::PcmFrame>, Error>> {
        ready(Ok(None))
    }
}

fn assert_spoken_uplink(source: &mut Source) {
    let uplink = VoiceInput::default();
    for _ in 0..4 {
        source.capture(Some(spoken_frame()), &uplink).unwrap();
    }
    assert!(uplink.0.borrow().iter().flatten().any(|&sample| sample != 0));
}

fn spoken_frame() -> MicFrame {
    MicFrame {
        format: PcmFormat {
            rate: 16000,
            width: 2,
            channels: 1,
        },
        payload: 5000_i16.to_le_bytes().repeat(320).into(),
    }
}
