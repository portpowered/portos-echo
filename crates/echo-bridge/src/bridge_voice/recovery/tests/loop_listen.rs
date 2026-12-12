use super::*;
use crate::bridge_codex::ClientTool;
use crate::bridge_voice::{Event, MediaEvent, Notice, VoicePort};
use crate::bridge_wake::{CallInbox, Wake, WakeInbox, WakeMode, WakeOrigin, cron};
use echo_link::fake::Command;
use serde_json::json;
use std::{cell::RefCell, sync::Arc};

const WINDOW: Duration = Duration::from_secs(3);

#[tokio::test(start_paused = true)]
async fn wake_loop_listen_portos_text() {
    quiet_loop(WakeOrigin::Portos).await;
}

#[tokio::test(start_paused = true)]
async fn wake_loop_listen_timer() {
    quiet_loop(WakeOrigin::Timer).await;
}

/// The Echo's own setting: a text start without `remote_mic` has no device
/// run, so its ticks ask the device for none (dev.59 to dev.61: one
/// unanswered request left every later reply unplayed).
#[tokio::test(start_paused = true)]
async fn a_text_loop_without_remote_mic_asks_the_device_for_no_run() {
    cron::with_loop_fixture(async |_, timers, voice, session, inbox| {
        let start = admit(WakeOrigin::Portos, false, false).await;
        arm(&timers, session.token(), 15).await;
        let (fixture, mut events) = Satellite::new().await;
        let (input, media) = mpsc::channel(4);
        let seen = Seen::default();
        let mut port = TestVoice {
            inbox,
            media,
            seen: &seen,
            stop: None,
        };
        let mut work = run(&fixture.link, &mut events, &mut port, (start, session), &seen);
        settle_reply(&mut work, &input, (&fixture.tx, &fixture.observer), || {});
        advance(Duration::from_secs(15)).await;
        let _ = cron::poll_loop_fixture(&timers, &voice);
        settle_reply(&mut work, &input, (&fixture.tx, &fixture.observer), || {});
        pump(work.as_mut());
        assert_eq!((fixture.link.requests(), seen.opened.get()), (0, 0));
        assert_eq!(*seen.skipped.borrow(), ["no_device_run"]);
    })
    .await
    .unwrap();
}

async fn quiet_loop(origin: WakeOrigin) {
    let stops = cron::with_loop_fixture(async |_, timers, voice, session, inbox| {
        let start = admit_text(origin, false).await;
        let id = arm(&timers, session.token(), 15).await;
        let token = session.token().clone();
        let stop = timers
            .client_tools()
            .into_iter()
            .find(|tool| tool.spec()["name"] == "stop_loop")
            .unwrap();
        let (fixture, mut events) = Satellite::new().await;
        let (input, media) = mpsc::channel(4);
        let seen = Seen::default();
        let mut port = TestVoice {
            inbox,
            media,
            seen: &seen,
            stop: Some((stop, token, id)),
        };
        let mut work = run(&fixture.link, &mut events, &mut port, (start, session), &seen);
        settle_reply(&mut work, &input, (&fixture.tx, &fixture.observer), || {
            assert_eq!(fixture.link.requests(), 0);
        });
        advance(Duration::from_secs(15)).await;
        let _ = cron::poll_loop_fixture(&timers, &voice);
        settle_reply(&mut work, &input, (&fixture.tx, &fixture.observer), || {
            assert_eq!(fixture.link.requests(), 0);
        });
        assert_eq!((fixture.link.requests(), seen.opened.get()), (1, 0));
        let speech = open_mic(&fixture.link, &fixture.tx);
        pump(work.as_mut());
        assert_eq!(seen.opened.get(), 1);
        assert!(seen.delivered.borrow()[0].ends_with("Synthetic tick (tick 1)"));
        speak(&speech);
        let stats = work.await.unwrap();
        assert!(stats.microphone_frames > 0);
        assert_eq!(seen.stop.borrow().as_deref(), Some(r#"{"stopped":["w_1"]}"#));
        advance(Duration::from_secs(15)).await;
        let _ = cron::poll_loop_fixture(&timers, &voice);
        assert_eq!(
            (
                fixture.link.requests(),
                seen.opened.get(),
                seen.delivered.borrow().len()
            ),
            (1, 1, 1)
        );
    })
    .await
    .unwrap();
    assert_eq!(stops, [("w_1".into(), "voice".into())]);
}

#[derive(Clone, Copy)]
enum RetireAt {
    BeforePlayed,
    PendingCapture,
    OpenCapture,
}

impl RetireAt {
    /// The traced reason the retired loop's tick opened no capture.
    fn skipped(self) -> &'static [&'static str] {
        match self {
            Self::BeforePlayed => &["window"],
            Self::PendingCapture => &["inactive"],
            Self::OpenCapture => &[],
        }
    }
}

#[tokio::test(start_paused = true)]
async fn wake_loop_listen_retires_only_the_owning_loop() {
    for at in [RetireAt::BeforePlayed, RetireAt::PendingCapture, RetireAt::OpenCapture] {
        let stops = cron::with_loop_fixture(async |_, timers, voice, session, inbox| {
            let token = session.token().clone();
            let first = arm(&timers, &token, 15).await;
            let second = arm(&timers, &token, 18).await;
            let (fixture, mut events) = Satellite::new().await;
            let seen = Seen::default();
            let (input, media) = mpsc::channel(4);
            let mut port = TestVoice {
                inbox,
                media,
                seen: &seen,
                stop: None,
            };
            let start = admit_text(WakeOrigin::Portos, false).await;
            let mut work = run(&fixture.link, &mut events, &mut port, (start, session), &seen);
            let speaker = (&fixture.tx, &fixture.observer);
            settle_reply(&mut work, &input, speaker, || {});
            advance(Duration::from_secs(15)).await;
            let _ = cron::poll_loop_fixture(&timers, &voice);
            let reply = start_reply(&mut work, &input, &fixture.observer);
            let first_opened = matches!(at, RetireAt::OpenCapture);
            let speech = match at {
                RetireAt::BeforePlayed => {
                    retire(&timers, &token, &first).await;
                    played(&mut work, reply, speaker);
                    None
                }
                RetireAt::PendingCapture | RetireAt::OpenCapture => {
                    played(&mut work, reply, speaker);
                    let speech = open_mic(&fixture.link, &fixture.tx);
                    if first_opened {
                        pump(work.as_mut());
                        assert_eq!(seen.opened.get(), 1);
                    }
                    retire(&timers, &token, &first).await;
                    Some(speech)
                }
            };
            check_next_loop(
                &mut work,
                &input,
                &fixture,
                (&timers, &voice),
                &seen,
                (speech, first_opened),
            )
            .await;
            retire(&timers, &token, &second).await;
            work.await.unwrap();
            assert_eq!(*seen.skipped.borrow(), at.skipped());
        })
        .await
        .unwrap();
        assert_eq!(
            stops,
            [("w_1".into(), "delegate".into()), ("w_2".into(), "delegate".into())]
        );
    }
}

async fn check_next_loop(
    work: &mut Pin<Box<impl Future<Output = Result<crate::bridge_voice::Stats, Error>>>>,
    input: &mpsc::Sender<MediaEvent>,
    fixture: &Satellite,
    (timers, voice): (&cron::Timers, &Voice),
    seen: &Seen,
    (speech, first_opened): (Option<mpsc::Sender<MicFrame>>, bool),
) {
    let link = &fixture.link;
    let speaker = (&fixture.tx, &fixture.observer);
    let requests = usize::from(speech.is_some());
    if let Some(speech) = &speech {
        speak(speech);
    }
    pump(work.as_mut());
    assert_eq!(
        (link.requests(), seen.opened.get(), seen.audible.get()),
        (requests, usize::from(first_opened), 0)
    );
    advance(Duration::from_secs(3)).await;
    let _ = cron::poll_loop_fixture(timers, voice);
    settle_reply(work, input, speaker, || assert_eq!(link.requests(), requests));
    assert!(seen.delivered.borrow()[1].starts_with("[Loop w_2 "));
    assert_eq!(link.requests(), requests + 1);
    let speech = open_mic(link, speaker.0);
    pump(work.as_mut());
    speak(&speech);
    pump(work.as_mut());
    assert_eq!(seen.opened.get(), usize::from(first_opened) + 1);
    assert!(seen.audible.get() > 0);
}

fn run<'a>(
    link: &'a Link,
    events: &'a mut Events,
    port: &'a mut TestVoice<'a>,
    (start, session): (Run, crate::bridge_world::SessionPort),
    seen: &'a Seen,
) -> Pin<Box<impl Future<Output = Result<crate::bridge_voice::Stats, Error>> + 'a>> {
    // Construct the silent microphone before awaiting so its sender drops here.
    let scoped = start
        .with_loop_listen(Some(WINDOW))
        .scope(crate::bridge_voice::run_opened(
            link,
            events,
            Mic("quiet text".into(), Some(mpsc::channel(1).1)),
            port,
            (options(None), Instant::now(), Some(session)),
            pending(),
            move |notice| {
                match notice {
                    Notice::LoopMicOpened => seen.opened.set(seen.opened.get() + 1),
                    Notice::LoopMicSkipped(reason) => seen.skipped.borrow_mut().push(reason),
                    _ => {}
                }
                Ok(())
            },
        ));
    Box::pin(async move {
        let (result, settlement) = scoped.await;
        assert!(settlement.is_none());
        result
    })
}

struct Satellite {
    link: Link,
    observer: Observer,
    tx: mpsc::Sender<LinkEvent<Mic>>,
}

impl Satellite {
    async fn new() -> (Self, Events) {
        let observer = Observer::default();
        let link = Link::with_playback(&observer).await;
        link.0.lock().unwrap().current = Some("quiet");
        let (tx, rx) = mpsc::channel(4);
        (Self { link, observer, tx }, Events(rx))
    }
}

async fn arm(timers: &cron::Timers, token: &Arc<()>, every: u64) -> String {
    let args = json!({"label":"Alarm","every_seconds":every,"prompt":"Synthetic tick"});
    let result = timers
        .runner_tool("start_loop", &args, Some(token))
        .await
        .unwrap()
        .unwrap();
    result.content["id"].as_str().unwrap().to_owned()
}

async fn retire(timers: &cron::Timers, token: &Arc<()>, id: &str) {
    let result = timers
        .runner_tool("stop_loop", &json!({"id":id}), Some(token))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.content, json!({"stopped":[id]}));
}

#[derive(Default)]
struct Seen {
    delivered: RefCell<Vec<String>>,
    opened: Cell<usize>,
    skipped: RefCell<Vec<&'static str>>,
    audible: Cell<usize>,
    silence: Cell<usize>,
    uplink_ready: tokio::sync::Notify,
    stop: RefCell<Option<String>>,
}

struct TestVoice<'a> {
    inbox: CallInbox,
    media: mpsc::Receiver<MediaEvent>,
    seen: &'a Seen,
    stop: Option<(ClientTool, Arc<()>, String)>,
}

impl<'a> VoicePort for TestVoice<'a> {
    fn bind_session(&mut self, run: Option<Arc<()>>) {
        self.inbox.bind_run(run);
    }
    fn wake_pending(&self) -> bool {
        self.inbox.pending()
    }
    fn wake_ready(&self) -> impl Future<Output = ()> + use<'a> {
        self.inbox.ready()
    }
    async fn deliver_wake(
        &mut self,
        _: Instant,
        _: impl Future<Output = ()>,
    ) -> Result<crate::bridge_voice::WakeReply, Error> {
        self.inbox
            .deliver(async |wake| {
                self.seen.delivered.borrow_mut().push(wake.text.clone());
                Ok(())
            })
            .await
    }
    fn send(&self, frame: echo_media::PcmFrame) -> Result<(), Error> {
        if frame.iter().any(|sample| sample.unsigned_abs() > 1000) {
            self.seen.audible.set(self.seen.audible.get() + 1);
        } else if frame.iter().all(|&sample| sample == 0) {
            self.seen.silence.set(self.seen.silence.get() + 1);
        }
        self.seen.uplink_ready.notify_one();
        Ok(())
    }
    async fn next(&mut self) -> Result<MediaEvent, Error> {
        if self.seen.audible.get() > 0
            && let Some((stop, token, id)) = self.stop.take()
        {
            let receipt = stop.scoped_output(json!({"id":id}).to_string(), token).await;
            self.seen.stop.replace(Some(receipt));
            return Ok(MediaEvent::control(Event::SpeechStopped));
        }
        self.media.recv().await.ok_or(Error::Unavailable)
    }
    fn ready_audio(&mut self) -> impl Future<Output = Result<Option<echo_media::PcmFrame>, Error>> {
        ready(Ok(None))
    }
}

fn pump<F: Future>(mut work: Pin<&mut F>) {
    for _ in 0..32 {
        assert_pending(work.as_mut());
    }
}

fn start_reply<W: Future>(work: &mut Pin<Box<W>>, input: &mpsc::Sender<MediaEvent>, observer: &Observer) -> usize {
    // The fake provider answers after the bridge has delivered the tick.
    pump(work.as_mut());
    let stops = observer.commands().iter().filter(|cmd| **cmd == Command::Stop).count();
    input
        .try_send(MediaEvent::control(Event::ReplyDone {
            text: "fixture reply".into(),
        }))
        .unwrap();
    pump(work.as_mut());
    assert_eq!(
        observer.commands().iter().filter(|cmd| **cmd == Command::Stop).count(),
        stops + 1
    );
    stops + 1
}

fn played<W: Future>(work: &mut Pin<Box<W>>, reply: usize, (tx, observer): (&mpsc::Sender<LinkEvent<Mic>>, &Observer)) {
    assert_eq!(
        observer.commands().iter().filter(|cmd| **cmd == Command::Stop).count(),
        reply
    );
    tx.try_send(LinkEvent::Played).unwrap();
    observer.finish(Ok(()));
    pump(work.as_mut());
}

fn settle_reply<W: Future>(
    work: &mut Pin<Box<W>>,
    input: &mpsc::Sender<MediaEvent>,
    speaker: (&mpsc::Sender<LinkEvent<Mic>>, &Observer),
    before_played: impl FnOnce(),
) {
    let reply = start_reply(work, input, speaker.1);
    before_played();
    played(work, reply, speaker);
}

fn open_mic(link: &Link, tx: &mpsc::Sender<LinkEvent<Mic>>) -> mpsc::Sender<MicFrame> {
    let (speech, frames) = mpsc::channel(4);
    link.queue_match_with(tx, Mic(String::new(), Some(frames)));
    speech
}

fn speak(mic: &mpsc::Sender<MicFrame>) {
    for _ in 0..4 {
        mic.try_send(spoken_frame()).unwrap();
    }
}

#[path = "loop_listen/reservation.rs"]
mod reservation;
#[path = "loop_listen/wake_word.rs"]
mod wake_word;
#[path = "loop_listen/wyoming.rs"]
mod wyoming;

async fn admit_text(origin: WakeOrigin, listen: bool) -> Run {
    admit(origin, listen, true).await
}

async fn admit(origin: WakeOrigin, listen: bool, remote_mic: bool) -> Run {
    let voice = Voice::default();
    voice.observe(&ServeNotice::Ready).unwrap();
    let (_lease, rx) = watch::channel(());
    let inbox = WakeInbox::new(voice.clone(), rx, None);
    let mut reply = pin!(async {
        if matches!(origin, WakeOrigin::Timer) {
            assert!(!listen);
            let _ = inbox
                .post(Wake {
                    origin,
                    text: "Synthetic timer".into(),
                    params: None,
                    speak: true,
                    mode: WakeMode::InjectOrStart,
                    loop_id: None,
                })
                .await;
        } else {
            let _ = inbox
                .portos(
                    StartSession {
                        initial_text: Some("Synthetic alarm".into()),
                        listen,
                        reason: "fixture".into(),
                        context: None,
                        when_active: WhenActive::Deliver,
                    },
                    Instant::now(),
                )
                .await;
        }
    });
    assert_pending(reply.as_mut());
    let start = voice.next_start().await;
    assert_eq!(start.payload.listen, listen);
    let admission = prepare(
        (&Link::default(), &mut Events(mpsc::channel(1).1)),
        (&voice, start),
        &Options {
            silent: || Mic::idle(""),
            buffered: |run, _| run,
            remote_mic,
        },
        (&mut false, &mut Gate::new(None)),
        &mut |_| Ok(()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(admission.followup, listen);
    admission.remote.unwrap()
}

fn options(listen_timeout: Option<Duration>) -> crate::bridge_voice::Options {
    crate::bridge_voice::Options {
        listen_timeout,
        session_max: Duration::from_secs(60),
        reply_lead_ms: 200,
        response_deadline: Instant::now() + Duration::from_secs(5),
        played_timeout: Duration::from_secs(1),
        muted: false,
    }
}

fn spoken_frame() -> MicFrame {
    MicFrame {
        format: PcmFormat {
            rate: 16000,
            width: 2,
            channels: 1,
        },
        payload: 5000_i16.to_le_bytes().repeat(320).into(),
    }
}
