//! T1: a connection's sign-in waits for the phone (MCP connections Task 7).
//! While it waits, the listen window does not end a silent run; when it stops
//! waiting, the idle window starts again from then.
use super::*;
use std::rc::Rc;

struct WaitingPort {
    media: Port,
    waiting: Rc<Cell<bool>>,
}

impl VoicePort for WaitingPort {
    fn send(&self, frame: echo_media::PcmFrame) -> Result<(), Error> {
        self.media.send(frame)
    }

    async fn next(&mut self) -> Result<MediaEvent, Error> {
        self.media.next().await
    }

    fn ready_audio(&mut self) -> impl Future<Output = Result<Option<echo_media::PcmFrame>, Error>> {
        self.media.ready_audio()
    }

    fn connect_waiting(&self) -> bool {
        self.waiting.get()
    }
}

#[tokio::test(start_paused = true)]
async fn voice_listen_connect_waiting_holds_the_idle_end() {
    let observer = Observer::default();
    let mut client = FakeConnector::new(observer.clone()).connect().await.unwrap();
    let mut events = client.events().unwrap();
    observer.wake("Computer", vec![]);
    let Some(LinkEvent::Wake(microphone)) = events.recv().await.unwrap() else {
        unreachable!()
    };
    let (tx, rx) = mpsc::channel(64);
    let waiting = Rc::new(Cell::new(true));
    let mut port = WaitingPort {
        media: Port(rx, Rc::default()),
        waiting: Rc::clone(&waiting),
    };
    let played = Cell::new(0);
    let mut work = Box::pin(super::super::super::run(
        &client,
        &mut events,
        microphone,
        &mut port,
        Options {
            listen_timeout: Some(Duration::from_secs(15)),
            session_max: Duration::from_secs(600),
            reply_lead_ms: 200,
            response_deadline: Instant::now() + Duration::from_secs(10),
            played_timeout: Duration::from_secs(1),
            standalone_world: crate::bridge_world::Controller::for_voice_fixture,
            muted: false,
        },
        std::future::pending(),
        |notice| {
            if matches!(notice, Notice::ReplyPlayed) {
                played.set(played.get() + 1);
            }
            Ok(())
        },
    ));
    // "Scan the QR code": the reply plays, then the phone takes its time.
    reply(&tx, -5000).await;
    super::settle(&mut work, &observer, &played, 1).await;
    tokio::time::advance(Duration::from_secs(300)).await;
    poll(work.as_mut()).await;
    assert!(!observer.commands().contains(&Command::EndRun));
    // The sign-in finished: the idle window runs again from now.
    waiting.set(false);
    tx.send(MediaEvent::control(Event::Other)).await.unwrap();
    poll(work.as_mut()).await;
    tokio::time::advance(Duration::from_secs(14)).await;
    poll(work.as_mut()).await;
    assert!(!observer.commands().contains(&Command::EndRun));
    tokio::time::advance(Duration::from_secs(1)).await;
    assert!(work.await.is_ok());
    assert!(observer.commands().contains(&Command::EndRun));
}
