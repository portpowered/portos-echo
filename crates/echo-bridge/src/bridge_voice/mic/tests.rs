use super::{Error, MicFrame, PcmFrame, Source, VoicePort};
use echo_link::PcmFormat;
use std::{cell::RefCell, io::Write};

#[derive(Default)]
struct Port(RefCell<Vec<PcmFrame>>);

impl VoicePort for Port {
    fn send(&self, frame: PcmFrame) -> Result<(), Error> {
        self.0.borrow_mut().push(frame);
        Ok(())
    }

    async fn next(&mut self) -> Result<crate::bridge_codex::MediaEvent, Error> {
        std::future::pending().await
    }

    fn ready_audio(&mut self) -> impl Future<Output = Result<Option<PcmFrame>, Error>> {
        std::future::ready(Ok(None))
    }
}

fn chunk(rate: u32, samples: usize, marker: i16) -> MicFrame {
    MicFrame {
        format: PcmFormat {
            rate,
            width: 2,
            channels: 1,
        },
        payload: marker.to_le_bytes().repeat(samples).into(),
    }
}

#[test]
fn stalled_tap_never_blocks_voice() {
    let mut source = Source::new(200, false).unwrap();
    let port = Port::default();
    let mut slow = source.mic_tap.subscribe();
    let mut fast = source.mic_tap.subscribe();

    for marker in 1..=100 {
        assert!(!source.capture(Some(chunk(16_000, 320, marker)), &port).unwrap());
        assert_eq!(fast.try_recv(), Some([marker; 320]));
        match marker {
            50 => assert_eq!(slow.dropped(), 0),
            51 => assert_eq!(slow.dropped(), 1),
            _ => {}
        }
    }
    let voice = port.0.into_inner();
    let held: Vec<_> = std::iter::from_fn(|| slow.try_recv()).collect();
    assert_eq!(voice, (1..=100).map(|i| [i; 320]).collect::<Vec<_>>());
    assert_eq!(held, voice[50..]);
    assert_eq!((fast.dropped(), slow.dropped()), (0, 50));
    writeln!(
        std::io::stdout().lock(),
        "MIC-01 voice={} fast=100 fast_dropped=0 held={} slow_dropped=50 first=51 last=100",
        voice.len(),
        held.len()
    )
    .unwrap();
}

#[test]
fn tap_off_without_subscriber() {
    let mut source = Source::new(200, false).unwrap();
    let port = Port::default();
    for marker in 1..=100 {
        assert!(!source.capture(Some(chunk(16_000, 320, marker)), &port).unwrap());
    }
    assert_eq!(source.mic_tap.publish_calls, 0);
    let mut reader = source.mic_tap.subscribe();
    assert_eq!(reader.try_recv(), None);
    assert!(!source.capture(Some(chunk(16_000, 320, 101)), &port).unwrap());
    assert_eq!(reader.try_recv(), Some([101; 320]));
    drop(reader);
    assert!(!source.capture(Some(chunk(16_000, 320, 102)), &port).unwrap());
    assert_eq!(source.mic_tap.publish_calls, 1);
    assert_eq!(port.0.into_inner(), (1..=102).map(|i| [i; 320]).collect::<Vec<_>>());
    writeln!(
        std::io::stdout().lock(),
        "MIC-02 voice=102 publish_without_reader=0 publish_with_reader=1 publish_after_drop=0"
    )
    .unwrap();
}

#[test]
fn tap_respects_capture_boundaries() {
    let mut source = Source::new(200, true).unwrap();
    let port = Port::default();
    let mut reader = source.mic_tap.subscribe();
    let mut unread = source.mic_tap.subscribe();
    assert!(source.capture(Some(chunk(24_000, 480, 99)), &port).unwrap());
    assert_eq!((port.0.borrow().len(), reader.try_recv()), (0, None));

    source.muted = false;
    for samples in [17, 900, 423, 1060] {
        assert!(!source.capture(Some(chunk(24_000, samples, 0)), &port).unwrap());
    }
    let before_finish = port.0.borrow().len();
    assert!(before_finish < 5);
    assert!(!source.capture(None, &port).unwrap());
    assert_eq!(port.0.into_inner(), [[0; 320]; 5]);
    assert_eq!(
        std::iter::from_fn(|| reader.try_recv()).collect::<Vec<_>>(),
        [[0; 320]; 5]
    );
    drop(source);
    assert_eq!(unread.try_recv(), None);

    let mut source = Source::new(200, false).unwrap();
    let port = Port::default();
    let mut reader = source.mic_tap.subscribe();
    assert!(!source.capture(Some(chunk(16_000, 319, 12)), &port).unwrap());
    assert!(!source.capture(None, &port).unwrap());
    assert_eq!(source.stats.microphone_tail, 319);
    assert_eq!((port.0.borrow().len(), reader.try_recv()), (0, None));
    writeln!(
        std::io::stdout().lock(),
        "MIC-03 muted=0 resampled=5 before_finish={before_finish} tail=319 padded=0 after_teardown=0"
    )
    .unwrap();
}

#[test]
fn tap_only_publishes_captured_pcm() {
    let mut source = Source::new(200, false).unwrap();
    let port = Port::default();
    let mut reader = source.mic_tap.subscribe();
    let mut invalid = chunk(16_000, 320, 99);
    invalid.payload = vec![1].into();
    assert_eq!(source.capture(Some(invalid), &port), Err(Error::Audio));
    assert_eq!((port.0.borrow().len(), reader.try_recv()), (0, None));

    let mut source = Source::new(200, false).unwrap();
    let mut reader = source.mic_tap.subscribe();
    source
        .send_silence(&mut None::<echo_link::fake::FakeRun>, &port)
        .unwrap();
    assert_eq!(port.0.into_inner(), [[0; 320]]);
    assert_eq!(reader.try_recv(), None);
    writeln!(
        std::io::stdout().lock(),
        "MIC-04 invalid=Audio invalid_voice=0 invalid_tap=0 silence_voice=1 silence_tap=0"
    )
    .unwrap();
}
