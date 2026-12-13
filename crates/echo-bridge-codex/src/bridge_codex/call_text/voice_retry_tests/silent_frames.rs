use super::*;

/// dev.57 on the Echo: after a 33 s agent turn the started voice sent only
/// digital silence (1278 frames, every peak 0) until `no_response`, because
/// any frame counted as the voice's turn. Silent RTP is not the voice
/// speaking: a voice asked to speak, twice, that sends only silence is still
/// silent when its waits lapse, and its answer goes on the screen.
#[tokio::test(start_paused = true)]
async fn a_live_voice_sending_only_silent_frames_stays_owed_its_answer() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let (mut io, mut server) = fixture();
    let (first, silent) = voice(None);
    for _ in 0..3 {
        silent.try_send([0; 320]).unwrap();
    }
    let client = async {
        let mut call = MediaCall::new(&mut io, first);
        call.call.setup_trace = Some(Trace::open(&path, "api_key").unwrap());
        call.open_with_text("synthetic typed request");
        call.start(&options(), vec![], deadline()).await?;
        call.text_turn_opened().await?;
        let end = Instant::now() + Duration::from_secs(30);
        while let Ok(event) = timeout_at(end, call.next()).await {
            assert!(event?.into_parts().1.is_none_or(|frame| frame == [0; 320]));
        }
        Ok::<_, crate::Error>(call.take_unspoken())
    };
    let remote = async {
        answer_then_start(&mut server).await;
        speech_requested(&mut server).await;
        speech_requested(&mut server).await;
    };
    let (result, ()) = tokio::join!(client, remote);
    drop(silent);
    assert!(result.unwrap().is_some(), "the silent voice's answer went unshown");
    assert_eq!(voice_rows(&path).last(), Some(&json!(["call.voice_silent", "asked"])));
}
