use super::*;
use crate::bridge_wake::{CallInbox, LiveWakes, PendingWake, Settlement, Wake, WakeMode, WakeOrigin};

struct WakePort {
    media: Port,
    inbox: CallInbox,
    sent: std::rc::Rc<RefCell<Vec<String>>>,
}

impl VoicePort for WakePort {
    fn bind_session(&mut self, run: Option<Arc<()>>) {
        self.inbox.bind(run.is_some());
    }
    fn wake_pending(&self) -> bool {
        self.inbox.pending()
    }
    fn wake_ready(&self) -> impl Future<Output = ()> + use<> {
        self.inbox.ready()
    }
    fn deliver_wake(
        &mut self,
        _: Instant,
        _: impl Future<Output = ()>,
    ) -> impl Future<Output = Result<crate::bridge_voice::WakeReply, Error>> {
        let wake = self.inbox.take().unwrap();
        self.sent.borrow_mut().push(wake.wake.text.clone());
        wake.settle(Settlement::Delivered);
        std::future::ready(Ok(crate::bridge_voice::WakeReply::Prompt(None)))
    }
    fn send(&self, frame: echo_media::PcmFrame) -> Result<(), Error> {
        self.media.send(frame)
    }
    async fn next(&mut self) -> Result<MediaEvent, Error> {
        self.media.next().await
    }
    fn ready_audio(&mut self) -> impl Future<Output = Result<Option<echo_media::PcmFrame>, Error>> {
        self.media.ready_audio()
    }
}

#[tokio::test(start_paused = true)]
async fn inject_waits_for_turn_boundary() {
    let observer = Observer::default();
    let mut client = FakeConnector::new(observer.clone()).connect().await.unwrap();
    let mut events = client.events().unwrap();
    observer.wake("Computer", vec![]);
    let Some(LinkEvent::Wake(microphone)) = events.recv().await.unwrap() else {
        unreachable!()
    };
    let (tx, rx) = mpsc::channel(64);
    let live = LiveWakes::default();
    let sent = std::rc::Rc::new(RefCell::new(Vec::new()));
    let mut port = WakePort {
        media: Port(rx, std::rc::Rc::default()),
        inbox: CallInbox::new(live.clone()),
        sent: sent.clone(),
    };
    let receipts = Cell::new(0);
    let mut work = Box::pin(super::super::super::run(
        &client,
        &mut events,
        microphone,
        &mut port,
        Options {
            listen_timeout: Some(Duration::from_secs(3)),
            session_max: Duration::from_secs(60),
            reply_lead_ms: 200,
            response_deadline: Instant::now() + Duration::from_secs(5),
            played_timeout: Duration::from_secs(1),
            standalone_world: crate::bridge_world::Controller::for_voice_fixture,
            muted: false,
        },
        std::future::pending(),
        |notice| {
            if matches!(notice, Notice::ReplyPlayed) {
                receipts.set(receipts.get() + 1);
            }
            Ok(())
        },
    ));
    tx.send(MediaEvent::control(Event::SpeechStarted)).await.unwrap();
    poll(work.as_mut()).await;
    assert!(live.enqueue(wake_marker()).is_ok());
    poll(work.as_mut()).await;
    assert!(sent.borrow().is_empty());
    tx.send(MediaEvent::control(Event::SpeechStopped)).await.unwrap();
    reply(&tx, 5000).await;
    wait_for_stop(&mut work, &observer).await;
    assert_eq!((receipts.get(), sent.borrow().len()), (0, 0));
    settle(&mut work, &observer, &receipts, 1).await;
    poll(work.as_mut()).await;
    assert_eq!(*sent.borrow(), ["Wake marker"]);
    reply(&tx, -5000).await;
    settle(&mut work, &observer, &receipts, 2).await;
    tokio::time::advance(Duration::from_secs(3)).await;
    let stats = work.await.unwrap();
    assert_eq!((receipts.get(), sent.borrow().len(), stats.quality.cuts), (2, 1, 0));
}

fn wake_marker() -> PendingWake {
    let wake = Wake {
        origin: WakeOrigin::Portos,
        text: "Wake marker".into(),
        params: None,
        speak: true,
        mode: WakeMode::InjectOnly,
        loop_id: None,
    };
    PendingWake::new(wake, None, None)
}

async fn wait_for_stop(
    work: &mut Pin<Box<impl Future<Output = Result<super::super::super::Stats, Error>>>>,
    observer: &Observer,
) {
    for _ in 0..50 {
        poll(work.as_mut()).await;
        if observer.commands().last() == Some(&Command::Stop) {
            return;
        }
        tokio::time::advance(Duration::from_millis(20)).await;
    }
    assert_eq!(observer.commands().last(), Some(&Command::Stop));
}
