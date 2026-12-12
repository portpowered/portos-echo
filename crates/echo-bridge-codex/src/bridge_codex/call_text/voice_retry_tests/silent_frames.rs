use super::*;

/// dev.57 on the Echo: after a 33 s agent turn the started voice sent only
/// digital silence (1278 frames, every peak 0) until `no_response`, and no
/// retry fired because any frame counted as the voice's turn. Silent RTP is
/// not the voice speaking: the bridge retries it after the wait.
#[tokio::test(start_paused = true)]
async fn a_live_voice_sending_only_silent_frames_is_started_once_more() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let (mut io, mut server) = fixture();
    let (spare, speaks) = voice(None);
    let (first, silent) = voice(Some(spare));
    for _ in 0..3 {
        silent.try_send([0; 320]).unwrap();
    }
    speaks.try_send([7; 320]).unwrap();
    let client = async {
        let mut call = MediaCall::new(&mut io, first);
        call.call.setup_trace = Some(Trace::open(&path, "api_key").unwrap());
        call.open_with_text("synthetic typed request");
        call.start(&options(), vec![], deadline()).await?;
        call.text_turn_opened().await?;
        let end = Instant::now() + Duration::from_secs(30);
        while let Ok(event) = timeout_at(end, call.next()).await {
            if let (_, Some(frame)) = event?.into_parts()
                && frame != [0; 320]
            {
                return Ok::<_, crate::Error>(Some(frame));
            }
        }
        Ok(None)
    };
    let remote = async {
        answer_then_start(&mut server).await;
        timeout(Duration::from_secs(30), stop_then_start(&mut server))
            .await
            .is_ok()
    };
    let (result, retried) = tokio::join!(client, remote);
    assert!(retried, "the silent voice was never stopped and started again");
    assert_eq!(result.unwrap(), Some([7; 320]));
    // The silent voice's uplink row, then its retry.
    assert_eq!(voice_rows(&path)[2], json!(["call.voice_retry", null]));
}
