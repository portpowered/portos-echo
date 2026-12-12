use super::*;
use crate::bridge_voice::{Source, voice_listen::capture};
use crate::bridge_wake::LoopCapture;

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
                let (lifetime, watch) = watch::channel(());
                let owner = LoopCapture {
                    cap: Instant::now() + Duration::from_secs(30),
                    lifetime: watch,
                };
                source.loop_reply = Some(owner.clone());
                let link = Link::default();
                let (tx, rx) = mpsc::channel(2);
                let (mut events, mut mic) = (Events(rx), Some(Mic::idle("quiet text start")));
                let counts = (&Cell::new(0), &VoiceInput::default());
                {
                    let started = Instant::now();
                    let mut work = pin!(acquire(&link, (&mut events, &mut mic), &mut source, base, counts));
                    assert_pending(work.as_mut());
                    tx.try_send(LinkEvent::RemoteCapture {
                        request_id: "wrong".into(),
                        run: Mic::idle(""),
                    })
                    .unwrap();
                    assert_pending(work.as_mut());
                    advance(Duration::from_millis(1999)).await;
                    let (reservation, deadline) = link.0.lock().unwrap().request.take().unwrap();
                    assert_eq!(deadline, started + Duration::from_secs(2));
                    tx.try_send(LinkEvent::RemoteCapture {
                        request_id: reservation.upgrade().unwrap().to_string(),
                        run: Mic::idle(""),
                    })
                    .unwrap();
                    advance(Duration::from_millis(1)).await;
                    assert!(!work.await);
                }
                assert!(source.controller.microphone_finished());
                assert_eq!(counts.0.get(), 0);
                if base.is_none() {
                    source.loop_reply = Some(owner);
                    {
                        let mut work = pin!(acquire(&link, (&mut events, &mut mic), &mut source, base, counts));
                        assert_pending(work.as_mut());
                        link.queue_match(&tx);
                        assert!(!work.await);
                    }
                    assert_eq!(counts.0.get(), 1);
                    window_expires(&mut source, &mut mic).await;
                    drop(lifetime);
                }
            })
            .await;
    }
}

/// GPT-Live is clocked by the call's input audio: while a text start's loop
/// tick waits for the device's run, the call keeps hearing paced silence. The
/// Echo left a 2 s hole there and no later tick was answered (dev.59).
#[tokio::test(start_paused = true)]
async fn unanswered_loop_capture_keeps_text_start_silence() {
    admit_text(WakeOrigin::Portos, false)
        .await
        .with_loop_listen(Some(WINDOW))
        .scope(async {
            let world = crate::bridge_world::Controller::new();
            let mut source =
                crate::bridge_world::scope(world.clone(), None, async { Source::new(200, false).unwrap() }).await;
            let session = world.loop_session(source.controller.token()).unwrap();
            assert!(world.set_loop_hold(session, Some(Instant::now() + Duration::from_secs(30))));
            let uplink = VoiceInput::default();
            // The text start's microphone ends: its paced silence begins.
            assert!(!source.capture(None, &uplink).unwrap());
            let (_lifetime, watch) = watch::channel(());
            source.loop_reply = Some(LoopCapture {
                cap: Instant::now() + Duration::from_secs(30),
                lifetime: watch,
            });
            let (_tx, rx) = mpsc::channel(2);
            let (mut events, mut mic) = (Events(rx), None);
            let (link, opened, started) = (Link::default(), Cell::new(0), Instant::now());
            assert!(!acquire(&link, (&mut events, &mut mic), &mut source, None, (&opened, &uplink)).await);
            assert_eq!(Instant::now(), started + Duration::from_secs(2));
            assert_eq!((opened.get(), uplink.0.get()), (0, 99));
        })
        .await;
}

async fn window_expires(source: &mut Source, mic: &mut Option<Mic>) {
    let uplink = VoiceInput::default();
    advance(WINDOW.saturating_sub(Duration::from_millis(1))).await;
    assert!(!source.retire_expired_loop_capture(mic));
    advance(Duration::from_millis(1)).await;
    capture::forward_frame(source, mic, Some(spoken_frame()), &uplink, &mut |_| Ok(())).unwrap();
    assert!(source.controller.microphone_finished());
    assert_eq!(uplink.0.get(), 0);
    assert!(mic.is_none());
}

async fn acquire(
    link: &Link,
    input: (&mut Events, &mut Option<Mic>),
    source: &mut Source,
    base: Option<Duration>,
    (opened, uplink): (&Cell<usize>, &VoiceInput),
) -> bool {
    let mut effective = options(base);
    let window = capture::loop_window(source, &effective);
    effective.listen_timeout = base.or(window);
    capture::capture_after_reply(
        link,
        input,
        (source, uplink, &mut None),
        &effective,
        window,
        pending(),
        &mut |notice| {
            if matches!(notice, Notice::LoopMicOpened) {
                opened.set(opened.get() + 1);
            }
            Ok(())
        },
    )
    .await
    .unwrap()
}

#[derive(Default)]
struct VoiceInput(Cell<usize>);

impl VoicePort for VoiceInput {
    fn send(&self, _: echo_media::PcmFrame) -> Result<(), Error> {
        self.0.set(self.0.get() + 1);
        Ok(())
    }
    async fn next(&mut self) -> Result<MediaEvent, Error> {
        pending().await
    }
    fn ready_audio(&mut self) -> impl Future<Output = Result<Option<echo_media::PcmFrame>, Error>> {
        ready(Ok(None))
    }
}
