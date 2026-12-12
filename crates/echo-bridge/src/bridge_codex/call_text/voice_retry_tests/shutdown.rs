use super::*;
use echo_link::fake::Command;
use std::{fs, future::poll_fn, task::Poll};

#[tokio::test(start_paused = true)]
async fn timer_store_failure_does_not_hold_voice_shutdown() {
    let (test, timers) = TimerRetry::armed().await;
    let (mut io, mut server) = fixture();
    let (mut peer, _frames) = voice(None);
    let applied = Arc::new(Notify::new());
    peer.held_answer = Some(applied.clone());
    let states = peer.states.clone();
    let (stop, stopping) = watch::channel(false);
    let observer = Observer::default();
    let mut work = Box::pin(timer_generation_fixture(
        &mut io,
        peer,
        timers,
        (test.trace.clone(), stopping, observer.clone()),
    ));
    let saved = test.saved();
    let directory = saved.parent().unwrap();
    let backup = directory.with_extension("offline");
    let remote = async {
        quiet_start(&mut server, |_| assert_quiet_claim(&saved, 1)).await;
        applied.notified().await;
        let before = fs::read(&saved).unwrap();
        fs::rename(directory, &backup).unwrap();
        fs::write(directory, b"block directory creation").unwrap();
        states.send_replace(PeerState::Failed);
        before
    };
    let before = tokio::select! {
        result = &mut work => panic!("generation returned before stop: {result:?}"),
        before = timeout(Duration::from_secs(65), remote) => before.unwrap(),
    };
    let store_failed = poll_fn(|cx| {
        assert!(work.as_mut().poll(cx).is_pending());
        if test
            .rows()
            .iter()
            .any(|row| row["event"] == "wake.store_failed" && row["operation"] == "settle")
        {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    });
    timeout(Duration::from_secs(5), store_failed).await.unwrap();
    stop.send_replace(true);
    let result = timeout(Duration::from_secs(5), work)
        .await
        .expect("generation must stop while the store is blocked");
    assert_eq!(result, Err(crate::Error::Unavailable));
    assert_eq!(observer.commands().last(), Some(&Command::Close));
    assert_eq!(fs::read(backup.join("wakes.json")).unwrap(), before);
}
