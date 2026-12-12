//! T1: a delegated turn that hands nothing back after the voice already spoke
//! its reply. The reply finishes one quiet grace after the turn resolved,
//! and a reaction the voice starts inside that grace still plays.
use super::*;

const GRACE: Duration = voice_wait::QUIET_HANDBACK_GRACE;

/// A delegated turn that ends with no final runner text to hand back.
fn resolved_empty() -> MediaEvent {
    MediaEvent::control(Event::TurnCompleted {
        thread: "thread-1".into(),
        turn: "turn-1".into(),
        answered: false,
        voice_owed: None,
    })
}

/// Start a run, ask, and let the voice speak one utterance in two bursts
/// while the delegated turn runs. The utterance ends before the turn does.
async fn spoken_during_the_turn<F: Future>(mut work: Pin<&mut F>, tx: &mpsc::Sender<Result<MediaEvent, Error>>) {
    send(tx, [speech(true)]).await;
    wait(work.as_mut(), 3).await;
    send(tx, [turn(true), speech(false), said("Okay,")]).await;
    send(tx, audible(10)).await;
    tick(work.as_mut(), 25).await;
    send(tx, [said(" here it is.")]).await;
    send(tx, audible(10)).await;
    tick(work.as_mut(), 25).await;
    send(tx, [done()]).await;
    tick(work.as_mut(), 40).await;
}

/// Run-3 on the Echo: the voice said its whole reply while the delegated turn
/// ran, the turn handed nothing back, and the voice said nothing more. The
/// spoken reply ends one quiet grace after the turn resolved and plays as
/// usual, not as `no_response` a window after its last sound under Thinking.
#[tokio::test(start_paused = true)]
async fn no_answer_reply_spoken_before_an_empty_handback_ends_after_the_quiet_grace() {
    let observer = Observer::default();
    let mut client = FakeConnector::new(observer.clone()).connect().await.unwrap();
    let mut events = client.events().unwrap();
    wake(&observer, 0);
    let mic = microphone(&mut events).await;
    let (mut port, tx) = port();
    let played = Cell::new(0);
    let mut work = Box::pin(run(
        &client,
        &mut events,
        mic,
        &mut port,
        guard(None),
        std::future::pending(),
        |notice| {
            played.set(played.get() + usize::from(matches!(notice, Notice::ReplyPlayed)));
            Ok(())
        },
    ));
    spoken_during_the_turn(work.as_mut(), &tx).await;
    send(&tx, [resolved_empty()]).await;
    pending(work.as_mut()).await;
    let resolved = Instant::now();
    tokio::time::advance(GRACE.saturating_sub(Duration::from_nanos(1))).await;
    pending(work.as_mut()).await;
    let commands = observer.commands();
    assert!(
        !commands.iter().any(|c| matches!(c, Command::Stop | Command::EndRun)),
        "{:?}",
        commands.last()
    );
    tokio::time::advance(Duration::from_nanos(1)).await;
    play(work.as_mut(), &observer).await;
    let stats = work.await.unwrap();
    // Played at the grace, after only the paced flush of the queued audio.
    assert!(Instant::now() - resolved < GRACE + Duration::from_secs(1));
    // Every frame the voice said is sent; the pacer's underrun fades add to it.
    assert_eq!(stats.reply_received, 20);
    assert!(stats.reply_sent >= 20);
    assert_eq!(played.get(), 1);
    assert_eq!(count(&observer, &Command::EndRun), 1);
    assert_eq!(cuts(&observer), 0);
}

/// Run-2 on the Echo: the same empty hand-back, and the voice reacts to it.
/// A reaction that starts inside the quiet grace and runs past it is the
/// answer: it plays to its done and is never cut at the grace.
#[tokio::test(start_paused = true)]
async fn no_answer_voice_reaction_to_an_empty_handback_plays_past_the_quiet_grace() {
    let observer = Observer::default();
    let mut client = FakeConnector::new(observer.clone()).connect().await.unwrap();
    let mut events = client.events().unwrap();
    wake(&observer, 0);
    let mic = microphone(&mut events).await;
    let (mut port, tx) = port();
    let played = Cell::new(0);
    let mut work = Box::pin(run(
        &client,
        &mut events,
        mic,
        &mut port,
        guard(None),
        std::future::pending(),
        |notice| {
            played.set(played.get() + usize::from(matches!(notice, Notice::ReplyPlayed)));
            Ok(())
        },
    ));
    spoken_during_the_turn(work.as_mut(), &tx).await;
    send(&tx, [resolved_empty()]).await;
    pending(work.as_mut()).await;
    let resolved = Instant::now();
    tokio::time::advance(GRACE.saturating_sub(Duration::from_millis(500))).await;
    pending(work.as_mut()).await;
    send(&tx, [said("Done.")]).await;
    for _ in 0..4 {
        send(&tx, audible(10)).await;
        tick(work.as_mut(), 10).await;
    }
    assert!(Instant::now() - resolved > GRACE);
    send(&tx, [done()]).await;
    play(work.as_mut(), &observer).await;
    let stats = work.await.unwrap();
    assert_eq!(stats.reply_received, 60);
    assert_eq!(played.get(), 1);
    assert_eq!(count(&observer, &Command::EndRun), 1);
    assert_eq!(cuts(&observer), 0);
}
