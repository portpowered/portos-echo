//! T1: the no-answer guard on the real run loop, memory-only ports, paused time.
//! The window runs from the user's end of speech; a resolved hand-off holds
//! the run for its answer; a silent model still ends the run.
use super::*;
use crate::bridge_voice::voice_wait::run_marks::MarkFields;
use std::cell::Cell;

const WINDOW: Duration = Duration::from_secs(60);
/// A window short enough for a reply to outlast it in a few hundred frames.
const SHORT: Duration = Duration::from_secs(2);
const GRACE: Duration = voice_wait::HANDBACK_GRACE;

fn guard(listen_timeout: Option<Duration>) -> Options {
    Options {
        listen_timeout,
        session_max: Duration::from_secs(600),
        reply_lead_ms: 200,
        response_deadline: Instant::now() + WINDOW,
        played_timeout: Duration::from_secs(5),
        muted: false,
    }
}

fn speech(started: bool) -> MediaEvent {
    MediaEvent::control(if started {
        Event::SpeechStarted
    } else {
        Event::SpeechStopped
    })
}

/// Hold the run pending across `seconds` of the paused clock.
async fn wait<F: Future>(mut work: Pin<&mut F>, seconds: u64) {
    pending(work.as_mut()).await;
    tokio::time::advance(Duration::from_secs(seconds)).await;
    pending(work.as_mut()).await;
}

/// Pace the queued answer out, then give the speaker's Played receipt.
async fn play<F: Future>(mut work: Pin<&mut F>, observer: &Observer) {
    for _ in 0..64 {
        if observer.commands().last() == Some(&Command::Stop) {
            break;
        }
        tick(work.as_mut(), 1).await;
    }
    assert_eq!(observer.commands().last(), Some(&Command::Stop));
    observer.finish(Ok(()));
}

fn answer() -> Vec<MediaEvent> {
    let mut events = vec![said("It's three.")];
    events.extend(audible(12));
    events.push(done());
    events
}

fn cuts(observer: &Observer) -> usize {
    observer
        .commands()
        .iter()
        .filter(|command| matches!(command, Command::Cut(_)))
        .count()
}

fn count(observer: &Observer, wanted: &Command) -> usize {
    observer.commands().iter().filter(|command| *command == wanted).count()
}

/// The call seen on the Echo: 44 s of question, a hand-off that resolves at
/// 54 s and an answer that starts at 62 s, past 60 s from the wake.
#[tokio::test(start_paused = true)]
async fn no_answer_long_question_and_slow_handoff_still_play_the_answer() {
    let observer = Observer::default();
    let mut client = FakeConnector::new(observer.clone()).connect().await.unwrap();
    let mut events = client.events().unwrap();
    wake(&observer, 0);
    let mic = microphone(&mut events).await;
    let (mut port, tx) = port();
    let played = Cell::new(0);
    let start = Instant::now();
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
    send(&tx, [speech(true)]).await;
    wait(work.as_mut(), 44).await;
    send(&tx, [speech(false)]).await;
    wait(work.as_mut(), 1).await;
    send(&tx, [turn(true)]).await;
    wait(work.as_mut(), 9).await;
    send(&tx, [turn(false)]).await;
    wait(work.as_mut(), 8).await;
    assert_eq!(Instant::now() - start, Duration::from_secs(62));
    send(&tx, answer()).await;
    play(work.as_mut(), &observer).await;
    let stats = work.await.unwrap();
    assert_eq!((stats.reply_received, stats.reply_sent), (12, 12));
    assert_eq!(played.get(), 1);
    assert_eq!(count(&observer, &Command::EndRun), 1);
    assert_eq!(cuts(&observer), 0);
}

/// The guard never fires while the user is still speaking, however long:
/// transcript text that keeps arriving renews the speech start's latch.
#[tokio::test(start_paused = true)]
async fn no_answer_never_fires_while_the_user_is_still_speaking() {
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
    send(&tx, [speech(true)]).await;
    // Ninety seconds of speech: past the expiry and the no-answer window.
    for _ in 0..9 {
        wait(work.as_mut(), 10).await;
        send(&tx, [partial("and then")]).await;
    }
    send(&tx, [speech(false)]).await;
    wait(work.as_mut(), 2).await;
    send(&tx, answer()).await;
    play(work.as_mut(), &observer).await;
    assert_eq!(work.await.unwrap().reply_sent, 12);
    assert_eq!(played.get(), 1);
    assert_eq!(cuts(&observer), 0);
}

/// A speech start with no transcript text after it holds the guard only
/// until it expires (owner, 2026-11-21): then the user counts as quiet, and
/// the guard fires one no-answer window later.
#[tokio::test(start_paused = true)]
async fn no_answer_fires_after_a_silent_speech_start_expires() {
    let expiry = voice_wait::run_marks::SPEECH_START_EXPIRY;
    let observer = Observer::default();
    let mut client = FakeConnector::new(observer.clone()).connect().await.unwrap();
    let mut events = client.events().unwrap();
    wake(&observer, 0);
    let mic = microphone(&mut events).await;
    let (mut port, tx) = port();
    let start = Instant::now();
    let mut work = Box::pin(run(
        &client,
        &mut events,
        mic,
        &mut port,
        guard(None),
        std::future::pending(),
        |_| Ok(()),
    ));
    send(&tx, [speech(true)]).await;
    // Held past the wake's own window, to the expiry; the window restarts.
    wait(work.as_mut(), expiry.as_secs()).await;
    tokio::time::advance(WINDOW.saturating_sub(Duration::from_nanos(1))).await;
    pending(work.as_mut()).await;
    tokio::time::advance(Duration::from_nanos(1)).await;
    assert_eq!(work.await, Err(Error::NoResponse));
    assert_eq!(Instant::now() - start, expiry + WINDOW);
}

fn partial(text: &str) -> MediaEvent {
    MediaEvent::control(Event::Transcript {
        role: "user".into(),
        text: text.into(),
        done: false,
    })
}

/// A hand-off resolved and its answer never starts. The run is unanswered at
/// the end of the no-answer window, and no sooner than the grace allows.
#[tokio::test(start_paused = true)]
async fn no_answer_resolved_handoff_without_an_answer_ends_after_its_grace() {
    for (resolved, ended) in [(54, 44 + 60), (100, 100 + 20)] {
        assert_eq!(GRACE, Duration::from_secs(20));
        let observer = Observer::default();
        let mut client = FakeConnector::new(observer.clone()).connect().await.unwrap();
        let mut events = client.events().unwrap();
        wake(&observer, 0);
        let mic = microphone(&mut events).await;
        let (mut port, tx) = port();
        let start = Instant::now();
        let mut work = Box::pin(run(
            &client,
            &mut events,
            mic,
            &mut port,
            guard(None),
            std::future::pending(),
            |notice| {
                assert!(!matches!(notice, Notice::ReplyPlayed));
                Ok(())
            },
        ));
        send(&tx, [speech(true)]).await;
        wait(work.as_mut(), 44).await;
        send(&tx, [speech(false), turn(true)]).await;
        wait(work.as_mut(), resolved - 44).await;
        send(&tx, [turn(false)]).await;
        // One nanosecond short of the deadline the run is still held.
        let held = Duration::from_secs(ended - resolved).saturating_sub(Duration::from_nanos(1));
        pending(work.as_mut()).await;
        tokio::time::advance(held).await;
        pending(work.as_mut()).await;
        tokio::time::advance(Duration::from_nanos(1)).await;
        assert_eq!(work.await, Err(Error::NoResponse), "resolved at {resolved} s");
        assert_eq!(Instant::now() - start, Duration::from_secs(ended));
        assert_eq!(count(&observer, &Command::EndRun), 0);
    }
}

/// A silent model is unanswered one window after the user stops speaking, and
/// one window after the wake when no speech was ever signalled.
#[tokio::test(start_paused = true)]
async fn no_answer_silent_model_ends_one_window_after_speech_stops() {
    for spoken in [0, 44] {
        let observer = Observer::default();
        let mut client = FakeConnector::new(observer.clone()).connect().await.unwrap();
        let mut events = client.events().unwrap();
        wake(&observer, 0);
        let mic = microphone(&mut events).await;
        let (mut port, tx) = port();
        let start = Instant::now();
        let mut work = Box::pin(run(
            &client,
            &mut events,
            mic,
            &mut port,
            guard(None),
            std::future::pending(),
            |_| Ok(()),
        ));
        if spoken > 0 {
            send(&tx, [speech(true)]).await;
            wait(work.as_mut(), spoken).await;
            send(&tx, [speech(false)]).await;
        }
        pending(work.as_mut()).await;
        tokio::time::advance(WINDOW.saturating_sub(Duration::from_nanos(1))).await;
        pending(work.as_mut()).await;
        tokio::time::advance(Duration::from_nanos(1)).await;
        assert_eq!(work.await, Err(Error::NoResponse), "spoke for {spoken} s");
        assert_eq!(Instant::now() - start, Duration::from_secs(spoken) + WINDOW);
        assert_eq!(cuts(&observer), 1);
        assert_eq!(count(&observer, &Command::EndRun), 0);
    }
}

/// After a reply, speech the model never answers is not a failed run: one
/// window after it stops, the run ends once, the usual way.
#[tokio::test(start_paused = true)]
async fn no_answer_unanswered_follow_up_speech_ends_the_run_without_a_failure() {
    let observer = Observer::default();
    let mut client = FakeConnector::new(observer.clone()).connect().await.unwrap();
    let mut events = client.events().unwrap();
    wake(&observer, 0);
    let mic = microphone(&mut events).await;
    let (mut port, tx) = port();
    let played = Cell::new(0);
    let lapsed = std::cell::RefCell::new(Vec::new());
    let mut work = Box::pin(run(
        &client,
        &mut events,
        mic,
        &mut port,
        guard(Some(Duration::from_secs(15))),
        std::future::pending(),
        |notice| {
            played.set(played.get() + usize::from(matches!(notice, Notice::ReplyPlayed)));
            if let Notice::Mark(mark @ voice_wait::Mark::Lapsed(_)) = notice {
                lapsed.borrow_mut().push(mark.fields());
            }
            Ok(())
        },
    ));
    send(&tx, answer()).await;
    play(work.as_mut(), &observer).await;
    for _ in 0..64 {
        if played.get() == 1 {
            break;
        }
        tick(work.as_mut(), 1).await;
    }
    assert_eq!(played.get(), 1);
    // One second into the listen window the user is heard, and nothing answers.
    wait(work.as_mut(), 1).await;
    send(&tx, [speech(true)]).await;
    wait(work.as_mut(), 2).await;
    send(&tx, [speech(false)]).await;
    pending(work.as_mut()).await;
    let stopped = Instant::now();
    tokio::time::advance(WINDOW.saturating_sub(Duration::from_nanos(1))).await;
    pending(work.as_mut()).await;
    assert_eq!(count(&observer, &Command::EndRun), 0);
    tokio::time::advance(Duration::from_nanos(1)).await;
    play(work.as_mut(), &observer).await;
    let stats = work.await.unwrap();
    assert!(Instant::now() - stopped < WINDOW + Duration::from_secs(5));
    assert_eq!(stats.reply_sent, 12);
    assert_eq!(played.get(), 1);
    assert_eq!(count(&observer, &Command::EndRun), 1);
    assert_eq!(cuts(&observer), 0);
    // A stopped turn owed an answer: the no-answer window, not the listen one.
    assert_eq!(lapsed.take(), [serde_json::json!({"window": "no_answer"})]);
}

/// The call seen on the Echo: a story that takes longer to tell than the
/// no-answer window. Its audio arrives as it is spoken, and it plays to the end.
/// The window here is two seconds and the story five: each paced frame costs
/// the test a thousand polls of the run, so the 70 s story of the call took
/// most of the 30 s a test is allowed.
#[tokio::test(start_paused = true)]
async fn no_answer_window_never_ends_a_reply_that_is_being_spoken() {
    let observer = Observer::default();
    let mut client = FakeConnector::new(observer.clone()).connect().await.unwrap();
    let mut events = client.events().unwrap();
    wake(&observer, 0);
    let mic = microphone(&mut events).await;
    let (mut port, tx) = port();
    let played = Cell::new(0);
    let start = Instant::now();
    let mut work = Box::pin(run(
        &client,
        &mut events,
        mic,
        &mut port,
        Options {
            response_deadline: start + SHORT,
            ..guard(None)
        },
        std::future::pending(),
        |notice| {
            played.set(played.get() + usize::from(matches!(notice, Notice::ReplyPlayed)));
            Ok(())
        },
    ));
    send(&tx, [said("Once upon a time")]).await;
    for _ in 0..10 {
        send(&tx, audible(25)).await;
        tick(work.as_mut(), 25).await;
    }
    // Two and a half windows of speech, and the run is still pending.
    assert_eq!(Instant::now() - start, Duration::from_secs(5));
    assert!(Instant::now() - start > 2 * SHORT);
    send(&tx, [done()]).await;
    play(work.as_mut(), &observer).await;
    let stats = work.await.unwrap();
    // Every frame received was played; the pacer may add a few of its own.
    assert_eq!(stats.reply_received, 250);
    assert!((250..260).contains(&stats.reply_sent), "{}", stats.reply_sent);
    assert_eq!(played.get(), 1);
    assert_eq!(count(&observer, &Command::EndRun), 1);
    assert_eq!(cuts(&observer), 0);
}

/// A reply that stops mid-speech and never finishes is unanswered one window
/// after its last sound, not one window after the wake.
#[tokio::test(start_paused = true)]
async fn no_answer_window_restarts_at_the_last_reply_audio_and_still_ends_a_stalled_reply() {
    let observer = Observer::default();
    let mut client = FakeConnector::new(observer.clone()).connect().await.unwrap();
    let mut events = client.events().unwrap();
    wake(&observer, 0);
    let mic = microphone(&mut events).await;
    let (mut port, tx) = port();
    let start = Instant::now();
    let mut work = Box::pin(run(
        &client,
        &mut events,
        mic,
        &mut port,
        guard(None),
        std::future::pending(),
        |notice| {
            assert!(!matches!(notice, Notice::ReplyPlayed));
            Ok(())
        },
    ));
    wait(work.as_mut(), 50).await;
    send(&tx, [said("Once upon")]).await;
    for _ in 0..10 {
        send(&tx, audible(25)).await;
        tick(work.as_mut(), 25).await;
    }
    // 55 s after the wake the reply has gone quiet. The first window would
    // have ended it at 60 s.
    assert_eq!(Instant::now() - start, Duration::from_secs(55));
    wait(work.as_mut(), 55).await;
    assert_eq!(work.await, Err(Error::NoResponse));
    let ended = Instant::now() - start;
    assert!(
        (Duration::from_secs(114)..=Duration::from_secs(116)).contains(&ended),
        "ended {ended:?} after the wake"
    );
    assert_eq!(count(&observer, &Command::EndRun), 0);
}

/// A delegated turn that ends with no final runner text to hand back.
fn resolved_empty() -> MediaEvent {
    MediaEvent::control(Event::TurnCompleted {
        thread: "thread-1".into(),
        turn: "turn-1".into(),
        answered: false,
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
    tokio::time::advance(voice_wait::QUIET_HANDBACK_GRACE.saturating_sub(Duration::from_nanos(1))).await;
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
    assert!(Instant::now() - resolved < voice_wait::QUIET_HANDBACK_GRACE + Duration::from_secs(1));
    assert_eq!((stats.reply_received, stats.reply_sent), (20, 20));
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
    tokio::time::advance(voice_wait::QUIET_HANDBACK_GRACE - Duration::from_millis(500)).await;
    pending(work.as_mut()).await;
    send(&tx, [said("Done.")]).await;
    for _ in 0..4 {
        send(&tx, audible(10)).await;
        tick(work.as_mut(), 10).await;
    }
    assert!(Instant::now() - resolved > voice_wait::QUIET_HANDBACK_GRACE);
    send(&tx, [done()]).await;
    play(work.as_mut(), &observer).await;
    let stats = work.await.unwrap();
    assert_eq!(stats.reply_received, 60);
    assert_eq!(played.get(), 1);
    assert_eq!(count(&observer, &Command::EndRun), 1);
    assert_eq!(cuts(&observer), 0);
}
