use super::{PERIOD, Samples, difference, gray};
use crate::bridge_endpoint::presence_fixture::{Input, decode};
use echo_svc_cron::presence::PresenceState;
use std::time::Duration;
use tokio::time::Instant;

#[tokio::test(start_paused = true)]
async fn motion_threshold() {
    let flat = gray(&decode(Input::Flat).unwrap()).unwrap();
    let shifted = gray(&decode(Input::Shifted).unwrap()).unwrap();
    assert_eq!((flat.len(), shifted.len()), (4800, 4800));
    assert_eq!(difference(&flat, &flat), 0.0);
    assert_eq!(difference(&flat, &shifted), 7.5);
    assert!(!seen(&[&flat, &flat, &flat], 6.0));
    assert!(seen(&[&flat, &shifted, &flat], 6.0));
    assert!(!seen(&[&flat, &shifted, &flat], 7.5));
}

fn seen(frames: &[&super::Luma], threshold: f64) -> bool {
    let mut samples = Samples::default();
    let start = Instant::now();
    for (index, frame) in frames.iter().enumerate() {
        let at = PERIOD * u32::try_from(index).unwrap();
        samples.update(start + at, at, 1, (*frame).clone(), threshold);
    }
    samples
        .presence
        .check(PresenceState::Present, Duration::ZERO, Duration::ZERO)
        .is_some()
}
