use super::*;

#[tokio::test]
async fn t3_voice_runtime_kill_overlay_clear_and_cancel_keep_one_generation() {
    let fixture = DeviceFixture::new(Reply::Chatgpt);
    let config = fixture.config();
    let observer = Observer::default();
    let trace_path = fixture.directory.path().join("runtime-trace");
    let kill_path = fixture.directory.path().join("bridge-kill");
    std::fs::write(&kill_path, []).unwrap();
    let mut options = runtime_options(&config.codex, Some(&config.screen), &trace_path);
    options.voice.kill_path = Some(&kill_path);
    let (stop, stopping) = tokio::sync::oneshot::channel();
    let work = fixture.backend.scope(crate::bridge_voice::execute(
        options,
        FakeConnector::new(observer.clone()),
        async || -> Result<echo_media::Peer, Error> { unreachable!("no wake, no peer") },
        async {
            stopping.await.unwrap();
        },
    ));
    let inspect = async {
        clear_kill_screen(&trace_path, &kill_path).await;
        presentation_owned(&trace(&trace_path));
        stop.send(()).unwrap();
    };
    let (result, ()) = Box::pin(tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        tokio::join!(work, inspect)
    }))
    .await
    .unwrap();
    assert_eq!(result, Ok(()));
    assert_eq!(
        observer.commands(),
        [Command::Connect, Command::Capture, Command::Probe, Command::Close]
    );
    fixture.released(1);
    for event in ["kill.enabled", "kill.cleared"] {
        assert_eq!(trace(&trace_path).iter().filter(|row| row["event"] == event).count(), 1);
    }
    assert_eq!(
        trace(&trace_path)
            .iter()
            .filter(|row| row["event"] == "run.started")
            .count(),
        0
    );
}

async fn clear_kill_screen(path: &Path, kill_path: &Path) {
    let mut screen = screen_stream(screen_address(path, 0).await).await;
    loop {
        let state = screen_state(&mut screen).await;
        if state["state"] == "error" {
            assert_eq!(
                state["message"],
                "Kill switch enabled. Run echo-bridge kill --clear with your config."
            );
            assert_eq!(state["relink"], false);
            break;
        }
    }
    std::fs::remove_file(kill_path).unwrap();
    loop {
        let state = screen_state(&mut screen).await;
        if state["state"] == "ready" {
            assert_eq!(state["message"], "Echo Live ready");
            break;
        }
        assert_eq!(state["state"], "error");
    }
}
