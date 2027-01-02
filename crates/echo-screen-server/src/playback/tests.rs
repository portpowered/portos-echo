use super::*;
use serde_json::Value;

fn play() -> Command {
    Command::PlayUri {
        uri: "https://radio.example.com/music.mp3?auth=synthetic".into(), // lint-rules: allow-literal mock player on loopback only
        title: Some("News".into()),
        source_type: SourceType::File,
        offset_in_milliseconds: 1200,
    }
}

fn report(id: &str, sequence: u64, state: State, position_ms: u64) -> Report {
    Report {
        id: id.into(),
        sequence,
        state,
        position_ms,
        error: None,
    }
}

#[tokio::test(start_paused = true)]
async fn only_observed_audio_advancement_completes_a_play_request() {
    let player = Player::new();
    assert_eq!(player.command(play()).await, Err("NOT_READY"));
    let (tx, mut rx) = mpsc::channel(8);
    let binding = player.bind(tx.downgrade()).unwrap();
    assert!(player.bind(tx.downgrade()).is_none());
    let observed = player.subscribe();
    let command = tokio::spawn({
        let player = player.clone();
        async move { player.command(play()).await }
    });
    let wire = rx.recv().await.unwrap().data();
    assert!(!wire.contains("radio.example.com"));
    assert!(!wire.contains("synthetic"));
    let json: Value = serde_json::from_str(&wire).unwrap();
    let id = json["id"].as_str().unwrap();
    assert_eq!(json["command"]["action"], "play-uri");
    assert_eq!(json["command"]["offsetInMilliseconds"], 1200);
    assert!(json["command"]["uri"].as_str().unwrap().ends_with("/0.mp3"));
    assert_eq!(player.command(Command::Pause).await, Err("BUSY"));
    assert_eq!(observed.borrow().state, State::Loading);
    assert!(player.report(&report(id, 1, State::Loading, 1200)));
    assert!(!player.report(&report(id, 1, State::Playing, 1300)));
    assert!(!player.report(&report(id, 2, State::Playing, 1200)));
    assert!(!player.report(&report("stale", 2, State::Playing, 1450)));
    tokio::time::advance(Duration::from_secs(7)).await;
    assert!(!command.is_finished());
    assert_eq!(observed.borrow().state, State::Loading);
    assert!(player.report(&report(id, 2, State::Playing, 1500)));
    let playback = command.await.unwrap().unwrap();
    assert_eq!(playback.state, State::Playing);
    assert_eq!(playback.title.as_deref(), Some("News"));
    assert_eq!(playback.position_ms, Some(1500));
    assert!(player.report(&report(id, 3, State::Playing, 2500)));
    assert_eq!(observed.borrow().position_ms, Some(2500));
    drop(binding);
    assert_eq!(*observed.borrow(), Playback::default());
    assert!(!player.report(&report(id, 4, State::Playing, 3500)));
}

#[tokio::test(start_paused = true)]
async fn timeout_cancels_the_track_and_its_late_report() {
    let player = Player::new();
    let (tx, mut rx) = mpsc::channel(8);
    let _binding = player.bind(tx.downgrade()).unwrap();
    let clock = tokio::time::Instant::now();
    assert_eq!(player.command(play()).await, Err("TIMEOUT"));
    assert_eq!(clock.elapsed(), Duration::from_millis(8500));
    let wire: Value = serde_json::from_str(&rx.recv().await.unwrap().data()).unwrap();
    let cancel: Value = serde_json::from_str(&rx.recv().await.unwrap().data()).unwrap();
    assert_eq!(cancel["command"]["action"], "cancel");
    assert_eq!(wire["id"], cancel["id"]);
    assert!(!player.report(&report(wire["id"].as_str().unwrap(), 1, State::Playing, 2200)));
    assert_eq!(player.subscribe().borrow().state, State::Error);
    assert_eq!(player.command(Command::Play).await, Err("NOT_READY"));
    assert_eq!(player.command(Command::Stop).await, Ok(Playback::default()));
    let clear: Value = serde_json::from_str(&rx.try_recv().unwrap().data()).unwrap();
    assert_eq!(clear["command"]["action"], "stop");
    assert_eq!(player.subscribe().borrow().state, State::Stopped);
    assert_eq!(player.command(Command::Stop).await, Ok(Playback::default()));
    assert!(rx.try_recv().is_err());
}
