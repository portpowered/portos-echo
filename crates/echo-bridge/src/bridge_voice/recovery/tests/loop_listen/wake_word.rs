//! T2: "Computer, I'm up" between a loop's ticks, in a timer-started run
//! whose tick listen found no capture: the wake word opens the loop's
//! capture and the spoken stop ends the loop.
use super::*;

#[tokio::test(start_paused = true)]
async fn a_wake_word_between_ticks_opens_the_loop_capture() {
    let stops = cron::with_loop_fixture(async |_, timers, voice, session, inbox| {
        let start = admit_text(WakeOrigin::Timer, false).await;
        let id = arm(&timers, session.token(), 15).await;
        let token = session.token().clone();
        let stop = timers
            .client_tools()
            .into_iter()
            .find(|tool| tool.spec()["name"] == "stop_loop")
            .unwrap();
        let (fixture, mut events) = Satellite::new().await;
        let (input, media) = mpsc::channel(4);
        let seen = Seen::default();
        let mut port = TestVoice {
            inbox,
            media,
            seen: &seen,
            stop: Some((stop, token, id)),
        };
        let mut work = run(&fixture.link, &mut events, &mut port, (start, session), &seen);
        settle_reply(&mut work, &input, (&fixture.tx, &fixture.observer), || {});
        advance(Duration::from_secs(15)).await;
        let _ = cron::poll_loop_fixture(&timers, &voice);
        settle_reply(&mut work, &input, (&fixture.tx, &fixture.observer), || {});
        // The tick's own listen went unanswered (no hassmic-start-run reply).
        advance(Duration::from_secs(3)).await;
        pump(work.as_mut());
        assert_eq!((fixture.link.requests(), seen.opened.get()), (1, 0));
        let (speech, frames) = mpsc::channel(4);
        fixture
            .tx
            .try_send(LinkEvent::Wake(Mic(String::new(), Some(frames))))
            .unwrap();
        pump(work.as_mut());
        assert_eq!(seen.opened.get(), 1);
        speak(&speech);
        work.await.unwrap();
        assert_eq!(seen.stop.borrow().as_deref(), Some(r#"{"stopped":["w_1"]}"#));
    })
    .await
    .unwrap();
    assert_eq!(stops, [("w_1".into(), "voice".into())]);
}
