use super::*;
use echo_contracts::endpoint::{StartSession, WhenActive};
use echo_link::{
    CutStats, Error as LinkError, LinkConnector, MicFrame, PcmFormat, PlayOutcome, RunFailure, RunStats,
    fake::{FakeConnector, FakeLink, Observer},
};
use std::{
    future::{pending, poll_fn, ready},
    num::NonZeroUsize,
    pin::{Pin, pin},
    sync::{Mutex, Weak},
    task::{Context, Poll, Waker},
};
use tokio::{
    sync::mpsc,
    time::{Instant, advance},
};

#[path = "loop_listen.rs"]
mod loop_listen;

#[derive(Default)]
struct Device {
    request: Option<(Weak<str>, Instant)>,
    requests: usize,
    current: Option<&'static str>,
    end_calls: usize,
}

#[derive(Default)]
struct Link(Mutex<Device>, Option<FakeLink>);

impl Link {
    fn requests(&self) -> usize {
        self.0.lock().unwrap().requests
    }

    async fn with_playback(observer: &Observer) -> Self {
        Self(
            Mutex::default(),
            Some(FakeConnector::new(observer.clone()).connect().await.unwrap()),
        )
    }

    fn queue_match(&self, tx: &mpsc::Sender<LinkEvent<Mic>>) {
        self.queue_match_with(tx, Mic::idle(""));
    }

    fn queue_match_with(&self, tx: &mpsc::Sender<LinkEvent<Mic>>, run: Mic) {
        let mut device = self.0.lock().unwrap();
        let (request, deadline) = device.request.take().expect("the bridge sent the capture request");
        assert!(Instant::now() < deadline);
        let request_id = request.upgrade().unwrap().to_string();
        let previous = device.current.replace("remote");
        assert!(previous.is_none() || self.1.is_some());
        tx.try_send(LinkEvent::RemoteCapture { request_id, run }).unwrap();
    }

    fn queue_replacement_wake(&self, tx: &mpsc::Sender<LinkEvent<Mic>>) {
        // Wyoming closes the previous run as it opens the replacement.
        assert_eq!(self.0.lock().unwrap().current.replace("Computer"), Some("remote"));
        tx.try_send(LinkEvent::Wake(Mic::idle("Computer"))).unwrap();
    }

    fn counts(&self) -> (usize, usize) {
        let device = self.0.lock().unwrap();
        (device.end_calls, usize::from(device.current.is_some()))
    }
}

struct Mic(String, Option<mpsc::Receiver<MicFrame>>);

impl Mic {
    fn idle(phrase: &str) -> Self {
        Self(phrase.into(), None)
    }
}

impl MicrophoneRun for Mic {
    fn wake_phrase(&self) -> &str {
        &self.0
    }
    async fn recv(&mut self) -> Result<Option<MicFrame>, LinkError> {
        match &mut self.1 {
            Some(frames) => Ok(frames.recv().await),
            None => pending().await,
        }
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

impl EchoLink for Link {
    type Events = Events;
    type ReplySink = <FakeLink as EchoLink>::ReplySink;
    type ReplySource = <FakeLink as EchoLink>::ReplySource;

    fn events(&mut self) -> Result<Events, LinkError> {
        unreachable!("the test supplies the scripted event stream")
    }
    fn reply_channel(&self, length: NonZeroUsize) -> (Self::ReplySink, Self::ReplySource) {
        self.1.as_ref().unwrap().reply_channel(length)
    }
    fn enable_capture(&self, _: u32) -> impl Future<Output = Result<(), LinkError>> + Send {
        poll_fn(|_| unreachable!())
    }
    fn probe(&self) -> impl Future<Output = Result<(), LinkError>> + Send {
        poll_fn(|_| unreachable!())
    }
    fn request_remote_capture(
        &self,
        id: Weak<str>,
        deadline: std::time::Instant,
    ) -> impl Future<Output = Result<(), LinkError>> + Send {
        poll_fn(move |_| {
            let mut device = self.0.lock().unwrap();
            let previous = device.request.replace((id.clone(), deadline.into()));
            assert!(previous.is_none());
            device.requests += 1;
            Poll::Ready(Ok(()))
        })
    }
    fn play_with_timeout(
        &self,
        format: PcmFormat,
        source: Self::ReplySource,
        budget: impl Into<echo_link::PlaybackTimeout> + Send,
    ) -> impl Future<Output = Result<PlayOutcome, LinkError>> + Send {
        self.1.as_ref().unwrap().play_with_timeout(format, source, budget)
    }
    fn cut_with_stats(&self) -> impl Future<Output = Result<CutStats, LinkError>> + Send {
        poll_fn(|_| unreachable!())
    }
    fn end_run(&self) -> impl Future<Output = Result<(), LinkError>> + Send {
        let mut device = self.0.lock().unwrap();
        device.end_calls += 1;
        device.current.take().expect("one open run to end");
        ready(Ok(()))
    }
    fn fail_run(&self, _: RunFailure) -> impl Future<Output = Result<(), LinkError>> + Send {
        poll_fn(|_| unreachable!())
    }
    fn pause(&self) -> impl Future<Output = Result<(), LinkError>> + Send {
        poll_fn(|_| unreachable!())
    }
    fn close(&self) -> impl Future<Output = Result<(), LinkError>> + Send {
        poll_fn(|_| unreachable!())
    }
}

fn assert_pending<F: Future>(future: Pin<&mut F>) {
    assert!(future.poll(&mut Context::from_waker(Waker::noop())).is_pending());
}

fn mic_start(voice: &Voice, lease: watch::Receiver<()>) -> impl Future<Output = Reply> + '_ {
    voice.observe(&ServeNotice::Ready).unwrap();
    voice.submit(
        StartSession {
            initial_text: None,
            listen: true,
            reason: "scripted microphone capture".into(),
            context: None,
            when_active: WhenActive::Deliver,
        },
        Instant::now(),
        lease,
        (Some(crate::bridge_wake::admission::SCREEN_START_WINDOW), None),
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
        Capture::Wake(_, _) => unreachable!("a correlated run is not a local wake"),
    };
    let (end_calls, open_runs) = link.counts();
    assert_eq!((end_calls, open_runs), (1, 0), "{outcome} at deadline");
}

#[derive(Clone, Copy, Debug)]
enum Refusal {
    Lease,
    Gate,
    GateAtDeadline,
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
    if matches!(cause, Refusal::GateAtDeadline) {
        advance(Duration::from_millis(1999)).await;
        tx.try_send(LinkEvent::Other).unwrap();
        // After consuming Other, the gate's next poll is beyond the deadline.
        assert_pending(capture.as_mut());
    }
    link.queue_match(&tx);
    match cause {
        Refusal::Lease => lease.send(()).unwrap(),
        Refusal::Gate => {
            std::fs::write(&marker, []).unwrap();
            advance(Duration::from_millis(20)).await;
        }
        Refusal::GateAtDeadline => {
            std::fs::write(&marker, []).unwrap();
            advance(Duration::from_millis(1)).await;
        }
        Refusal::Ending => end_tx.send(()).unwrap(),
    }
    let Capture::Refused(outcome) = capture.await.unwrap() else {
        unreachable!("{cause:?} admitted a device run");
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
        (Refusal::GateAtDeadline, "DISABLED"),
        (Refusal::Ending, "NOT_READY"),
    ] {
        let (reply, counts) = refuse_queued(cause).await;
        outcomes.push((cause, reply, code, counts));
    }
    let (admitted, (end_calls, open_runs)) = withdraw_reply_at_deadline().await;
    assert_eq!((admitted, end_calls, open_runs), (false, 1, 0), "withdrawn at deadline");
    for (cause, reply, code, counts) in outcomes {
        assert_eq!((reply, counts), (Reply::refused(code), (1, 0)), "{cause:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn queued_local_wake_replaces_remote_capture() {
    for lose_lease in [false, true] {
        let voice = Voice::default();
        let (lease, rx) = watch::channel(());
        let mut reply = pin!(mic_start(&voice, rx));
        assert_pending(reply.as_mut());
        let start = voice.next_start().await;
        let link = Link::default();
        let (tx, rx) = mpsc::channel(2);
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
        advance(Duration::from_millis(1999)).await;
        link.queue_match(&tx);
        link.queue_replacement_wake(&tx);
        let refusal = if lose_lease {
            lease.send(()).unwrap();
            unavailable()
        } else {
            advance(Duration::from_millis(1)).await;
            no_capture()
        };
        let Capture::Wake(run, outcome) = capture.await.unwrap() else {
            unreachable!(
                "replacement wake lost ownership, lose_lease={lose_lease}, counts={:?}",
                link.counts()
            );
        };
        assert_eq!(
            (run.wake_phrase(), outcome, link.counts()),
            ("Computer", refusal, (0, 1))
        );
        link.end_run().await.unwrap();
        assert_eq!(link.counts(), (1, 0));
    }
}
