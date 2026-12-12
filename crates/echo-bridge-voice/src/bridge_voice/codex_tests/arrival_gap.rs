//! T3 component: reply audio reaches the playout stamp at its source's cadence.
//!
//! Real time on the production runtime shape (two workers). A fake peer
//! sends reply PCM at a steady 20 ms while the session streams transcript
//! deltas, so the voice loop does its usual per-step work (world steps,
//! transcripts, microphone, pacing). `arrival_gap_max_ms` is stamped where
//! each reply frame is accepted for playout; a receive path that batches,
//! starves or blocks shows up there as a gap well above the cadence.
use super::*;
use crate::bridge_voice::{Options as VoiceOptions, ReplyQuality, Stats};
use echo_link::{
    EchoLink, LinkConnector, LinkEvent, LinkEvents, MicFrame,
    fake::{Command, FakeConnector, Observer},
};
use std::time::Duration;

/// Reply frames: five seconds of audio.
const FRAMES: u32 = 250;
const CADENCE: Duration = Duration::from_millis(20);
/// A transcript delta this often, as the Live session sends while speaking.
const DELTAS: Duration = Duration::from_millis(30);
/// The bound on any gap between accepted reply frames.
const GAP_BOUND_MS: u64 = 60;

async fn transcript(server: &mut Server, role: &str, text: &str, done: bool) {
    let (method, params) = if done {
        let params = json!({"threadId":"thread-1","role":role,"text":text});
        ("thread/realtime/transcript/done", params)
    } else {
        let params = json!({"threadId":"thread-1","role":role,"delta":text});
        ("thread/realtime/transcript/delta", params)
    };
    notification(server, method, params).await;
}

/// The peer's media thread: one frame per cadence slot, scheduled from the
/// start so a late slot never shifts the next. Returns its own worst gap.
fn steady(tx: mpsc::Sender<PcmFrame>) -> std::thread::JoinHandle<u64> {
    std::thread::spawn(move || {
        let start = Instant::now();
        let (mut last, mut worst) = (start, Duration::ZERO);
        for slot in 0..FRAMES {
            std::thread::sleep((start + CADENCE * slot).saturating_duration_since(Instant::now()));
            tx.blocking_send([1200; 320]).unwrap();
            let now = Instant::now();
            worst = worst.max(now.duration_since(last));
            last = now;
        }
        u64::try_from(worst.as_millis()).unwrap()
    })
}

fn voice_options() -> VoiceOptions {
    VoiceOptions {
        listen_timeout: None,
        session_max: Duration::from_secs(600),
        reply_lead_ms: 200,
        response_deadline: Instant::now() + Duration::from_secs(60),
        played_timeout: Duration::from_secs(1),
        standalone_world: crate::bridge_world::Controller::for_voice_fixture,
        muted: false,
    }
}

/// Run one voice turn over `call` until the bridge stops the device, then
/// let the device finish the run.
async fn turn<R, W>(call: &mut MediaCall<'_, R, W, Controlled>, observer: &Observer) -> Stats
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    let mut link = FakeConnector::new(observer.clone()).connect().await.unwrap();
    let mut events = link.events().unwrap();
    let wake = MicFrame {
        format: crate::bridge_audio::format(16_000),
        payload: vec![0; 1280].into(),
    };
    observer.wake("Computer", vec![wake]);
    let Some(LinkEvent::Wake(run)) = events.recv().await.unwrap() else {
        unreachable!("the device wakes first")
    };
    let pending = std::future::pending();
    let work = crate::bridge_voice::run(&link, &mut events, run, call, voice_options(), pending, |_| Ok(()));
    tokio::pin!(work);
    let stopped = async {
        while !observer.commands().contains(&Command::Stop) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let early = tokio::select! {
        result = &mut work => Some(result),
        () = stopped => None,
    };
    let result = if let Some(result) = early {
        result
    } else {
        observer.finish(Ok(()));
        work.await
    };
    result.unwrap()
}

/// The Live side: one long reply whose audio runs at the source cadence
/// while transcript deltas arrive alongside it.
/// The peer's sender outlives the reply: a closed one ends the call's media.
async fn reply(server: &mut Server, tx: &mpsc::Sender<PcmFrame>) -> u64 {
    start(server).await;
    transcript(server, "user", "Tell me a story", true).await;
    transcript(server, "assistant", "Once upon a time", false).await;
    let source = steady(tx.clone());
    while !source.is_finished() {
        tokio::time::sleep(DELTAS).await;
        transcript(server, "assistant", " and then", false).await;
    }
    let source_worst = source.join().unwrap();
    transcript(server, "assistant", "fixture reply", true).await;
    stop(server).await;
    source_worst
}

async fn measured() -> (ReplyQuality, u64) {
    let (mut io, mut server) = fixture();
    let (peer, _state, tx) = peer(true, None);
    let observer = Observer::default();
    let client = async {
        let mut call = MediaCall::new(&mut io, peer);
        call.start(&options(), vec![], deadline()).await.unwrap();
        let stats = turn(&mut call, &observer).await;
        call.close(deadline()).await.unwrap();
        *stats.quality
    };
    let world = crate::bridge_world::Controller::new();
    let work = async { tokio::join!(client, reply(&mut server, &tx)) };
    Box::pin(crate::bridge_world::scope(world, None, work)).await
}

#[test]
fn reply_frames_arrive_at_the_source_cadence_while_the_loop_works() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (quality, source_worst) = runtime.block_on(measured());
    let summary = format!(
        "source_worst_ms={source_worst} arrival_gap_max_ms={} late_arrivals={} underruns={}",
        quality.arrival_gap_max_ms, quality.late_arrivals, quality.underruns
    );
    std::io::Write::write_all(&mut std::io::stdout(), format!("ARRIVAL {summary}\n").as_bytes()).unwrap();
    // A host too loaded to keep the source itself steady proves nothing.
    assert!(source_worst < GAP_BOUND_MS, "{summary}");
    assert!(u64::from(quality.arrival_gap_max_ms) < GAP_BOUND_MS, "{summary}");
    assert_eq!(quality.underruns, 0, "{summary}");
}
