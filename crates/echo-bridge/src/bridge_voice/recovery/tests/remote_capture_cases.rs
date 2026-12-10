use super::*;
use echo_contracts::endpoint::{Reply, StartSession};
use echo_link::{CutStats, Error as LinkError, MicFrame, PcmFormat, PlayOutcome, ReplySink, RunFailure, RunStats};
use std::{
    future::pending,
    num::NonZeroUsize,
    pin::{Pin, pin},
    sync::{Mutex, Weak},
    task::{Context, Waker},
};
use tokio::{sync::mpsc, time::advance};

#[derive(Default)]
struct Device {
    request: Option<(Weak<str>, Instant)>,
    open_runs: usize,
    end_calls: usize,
}

#[derive(Default)]
struct Link(Mutex<Device>);

impl Link {
    fn queue_match(&self, tx: &mpsc::Sender<LinkEvent<Mic>>) {
        let mut device = self.0.lock().unwrap();
        let (request, deadline) = device.request.take().expect("the bridge sent the capture request");
        assert!(Instant::now() < deadline);
        let request_id = request.upgrade().unwrap().to_string();
        device.open_runs += 1;
        tx.try_send(LinkEvent::RemoteCapture { request_id, run: Mic }).unwrap();
    }

    fn counts(&self) -> (usize, usize) {
        let device = self.0.lock().unwrap();
        (device.end_calls, device.open_runs)
    }
}

struct Mic;

impl MicrophoneRun for Mic {
    fn wake_phrase(&self) -> &str {
        ""
    }
    async fn recv(&mut self) -> Result<Option<MicFrame>, LinkError> {
        pending().await
    }
    fn stats(&self) -> RunStats {
        RunStats::default()
    }
}

struct Events(mpsc::Receiver<LinkEvent<Mic>>);

impl LinkEvents for Events {
    type Run = Mic;

    async fn recv(&mut self) -> Result<Option<LinkEvent<Mic>>, LinkError> {
        Ok(self.0.recv().await)
    }
}

struct Sink;

impl ReplySink for Sink {
    async fn send(&self, _: Vec<u8>) -> Result<(), LinkError> {
        unreachable!("capture does not send reply frames")
    }
}

impl EchoLink for Link {
    type Events = Events;
    type ReplySink = Sink;
    type ReplySource = ();

    fn events(&mut self) -> Result<Events, LinkError> {
        unreachable!("the test supplies the scripted event stream")
    }
    fn reply_channel(&self, _: NonZeroUsize) -> (Sink, ()) {
        unreachable!("capture does not play replies")
    }
    async fn enable_capture(&self, _: u32) -> Result<(), LinkError> {
        unreachable!()
    }
    async fn probe(&self) -> Result<(), LinkError> {
        unreachable!()
    }
    async fn request_remote_capture(&self, id: Weak<str>, deadline: std::time::Instant) -> Result<(), LinkError> {
        let previous = self.0.lock().unwrap().request.replace((id, deadline.into()));
        assert!(previous.is_none());
        Ok(())
    }
    async fn play_with_timeout(&self, _: PcmFormat, (): (), _: Duration) -> Result<PlayOutcome, LinkError> {
        unreachable!()
    }
    async fn cut_with_stats(&self) -> Result<CutStats, LinkError> {
        unreachable!()
    }
    async fn end_run(&self) -> Result<(), LinkError> {
        let mut device = self.0.lock().unwrap();
        device.end_calls += 1;
        device.open_runs = device.open_runs.checked_sub(1).expect("one open run to end");
        Ok(())
    }
    async fn fail_run(&self, _: RunFailure) -> Result<(), LinkError> {
        unreachable!()
    }
    async fn pause(&self) -> Result<(), LinkError> {
        unreachable!()
    }
    async fn close(&self) -> Result<(), LinkError> {
        unreachable!()
    }
}

fn assert_pending<F: Future>(future: Pin<&mut F>) {
    assert!(future.poll(&mut Context::from_waker(Waker::noop())).is_pending());
}

fn mic_start(voice: &Voice, lease: watch::Receiver<()>) -> impl Future<Output = Reply> + '_ {
    voice.observe(&ServeNotice::Ready).unwrap();
    voice.start_for_screen(
        StartSession {
            initial_text: None,
            listen: true,
            reason: "scripted microphone capture".into(),
        },
        lease,
    )
}

#[tokio::test(start_paused = true)]
async fn remote_capture_admitted_at_the_deadline_is_read_and_ended() {
    let voice = Voice::default();
    let (_lease, rx) = watch::channel(());
    let mut reply = pin!(mic_start(&voice, rx));
    assert_pending(reply.as_mut());
    let start = voice.next_start().await;
    let link = Link::default();
    let (tx, rx) = mpsc::channel(1);
    let (mut events, mut muted, mut gate) = (Events(rx), false, Gate::new(None));
    let mut observe = |_| Ok(());
    let mut capture = pin!(capture(
        (&link, &mut events),
        &start,
        (&mut muted, &mut gate),
        pending(),
        &mut observe,
    ));
    assert_pending(capture.as_mut());
    // The future is held between polls while the device opens the run.
    advance(Duration::from_millis(1999)).await;
    link.queue_match(&tx);
    advance(Duration::from_millis(1)).await;
    let outcome = match capture.await.unwrap() {
        Capture::Matched(_) => {
            assert_eq!(link.counts(), (0, 1), "ownership transferred before teardown");
            link.end_run().await.unwrap();
            "matched"
        }
        Capture::Refused(reply) => {
            assert_eq!(reply, no_capture());
            "NOT_READY"
        }
        Capture::Wake(_) => panic!("a correlated run is not a local wake"),
    };
    let (end_calls, open_runs) = link.counts();
    println!("deadline: outcome={outcome} end_run={end_calls} open_runs={open_runs}");
    assert_eq!((end_calls, open_runs), (1, 0), "{outcome} at deadline");
}

#[derive(Clone, Copy, Debug)]
enum Refusal {
    Lease,
    Gate,
    Ending,
}

async fn refuse_queued(cause: Refusal) -> (Reply, (usize, usize)) {
    let voice = Voice::default();
    let (lease, rx) = watch::channel(());
    let mut reply = pin!(mic_start(&voice, rx));
    assert_pending(reply.as_mut());
    let start = voice.next_start().await;
    let link = Link::default();
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("kill");
    let (tx, rx) = mpsc::channel(1);
    let (mut events, mut muted, mut gate) = (Events(rx), false, Gate::new(Some(&marker)));
    let (end_tx, mut ending) = watch::channel(());
    let mut observe = |_| Ok(());
    let mut capture = pin!(capture(
        (&link, &mut events),
        &start,
        (&mut muted, &mut gate),
        async { ending.changed().await.unwrap() },
        &mut observe,
    ));
    assert_pending(capture.as_mut());
    link.queue_match(&tx);
    match cause {
        Refusal::Lease => lease.send(()).unwrap(),
        Refusal::Gate => {
            std::fs::write(&marker, []).unwrap();
            advance(Duration::from_millis(20)).await;
        }
        Refusal::Ending => end_tx.send(()).unwrap(),
    }
    let Capture::Refused(outcome) = capture.await.unwrap() else {
        panic!("{cause:?} admitted a device run");
    };
    (outcome, link.counts())
}

async fn withdraw_reply_at_deadline() -> (bool, (usize, usize)) {
    let voice = Voice::default();
    let (_lease, rx) = watch::channel(());
    let mut reply = Box::pin(mic_start(&voice, rx));
    assert_pending(reply.as_mut());
    let start = voice.next_start().await;
    let link = Link::default();
    let (tx, rx) = mpsc::channel(1);
    let (mut events, mut muted, mut gate) = (Events(rx), false, Gate::new(None));
    let options = Options {
        silent: || unreachable!("mic-only start"),
        buffered: |run, _| run,
        remote_mic: true,
    };
    let mut observe = |_| Ok(());
    let mut prepare = pin!(prepare(
        (&link, &mut events),
        (&voice, start),
        &options,
        (&mut muted, &mut gate),
        &mut observe,
    ));
    assert_pending(prepare.as_mut());
    advance(Duration::from_millis(1999)).await;
    link.queue_match(&tx);
    advance(Duration::from_millis(1)).await;
    drop(reply);
    (prepare.await.unwrap().is_some(), link.counts())
}

#[tokio::test(start_paused = true)]
async fn refused_capture_never_leaves_a_device_run_open() {
    let mut outcomes = Vec::new();
    for (cause, code) in [
        (Refusal::Lease, "NOT_READY"),
        (Refusal::Gate, "DISABLED"),
        (Refusal::Ending, "NOT_READY"),
    ] {
        let (reply, (end_calls, open_runs)) = refuse_queued(cause).await;
        println!("{cause:?}: reply={reply:?} end_run={end_calls} open_runs={open_runs}");
        outcomes.push((cause, reply, code, (end_calls, open_runs)));
    }
    let (admitted, (end_calls, open_runs)) = withdraw_reply_at_deadline().await;
    println!("deadline with withdrawn reply: admitted={admitted} end_run={end_calls} open_runs={open_runs}");
    assert_eq!((admitted, end_calls, open_runs), (false, 1, 0));
    for (cause, reply, code, counts) in outcomes {
        assert_eq!((reply, counts), (Reply::refused(code), (1, 0)), "{cause:?}");
    }
}
