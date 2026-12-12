use super::*;

#[test]
fn no_uplink_while_parked() {
    let mut source = Source::new(200, false).unwrap();
    let (port, _) = port();
    let frame = || MicFrame {
        format: crate::bridge_audio::format(16_000),
        payload: vec![42; 640].into(),
    };
    source.capture(Some(frame()), &port).unwrap();
    assert_eq!(port.sent.lock().unwrap().len(), 1);
    source
        .controller
        .park(Instant::now() + Duration::from_secs(120))
        .unwrap();
    source.capture(Some(frame()), &port).unwrap();
    source.capture(None, &port).unwrap();
    source
        .flush_uplink(&mut None::<echo_link::fake::FakeRun>, &port)
        .unwrap();
    assert_eq!(port.sent.lock().unwrap().len(), 1);
    assert!(source.controller.microphone_finished());
}
