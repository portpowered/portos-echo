use super::mixer::{Mixer, SAMPLES};

#[test]
fn clip_alone_plays_at_gain() {
    let mut mixer = Mixer::default();
    mixer.add_clip(&[2000; SAMPLES], 0.5);
    assert_eq!(mixer.next_frame(None), [1000; SAMPLES]);
}

#[test]
fn reply_ducks_clip_minus_12db() {
    let mut mixer = Mixer::default();
    mixer.add_clip(&[4000; 3 * SAMPLES], 1.0);
    let reply = [1000; SAMPLES];
    mixer.next_frame(Some(&reply));
    mixer.next_frame(Some(&reply));
    assert!(mixer.next_frame(Some(&reply)).iter().all(|&sample| sample.abs_diff(2004) <= 1));
}

#[test]
fn release_returns_in_300ms() {
    let mut mixer = Mixer::default();
    mixer.add_clip(&[4000; 18 * SAMPLES], 1.0);
    let reply = [1000; SAMPLES];
    for _ in 0..3 {
        mixer.next_frame(Some(&reply));
    }
    for _ in 0..14 {
        assert!(mixer.next_frame(None)[0] < 4000);
    }
    assert_eq!(mixer.next_frame(None), [4000; SAMPLES]);
}

#[test]
fn limiter_holds_full_scale() {
    for value in [i16::MAX, i16::MIN] {
        let mut mixer = Mixer::default();
        mixer.add_clip(&[value; SAMPLES], 1.0);
        assert!(mixer.next_frame(Some(&[value; SAMPLES])).iter().all(|&sample| {
            sample.signum() == value.signum() && sample.unsigned_abs() < 32767
        }));
    }
}

#[test]
fn barge_drops_reply_keeps_clip() {
    let mut mixer = Mixer::default();
    let mut pcm = [4000; 2 * SAMPLES];
    pcm[SAMPLES..].fill(6000);
    mixer.add_clip(&pcm, 1.0);
    mixer.next_frame(Some(&[1000; SAMPLES]));
    // Barge clears the reply input, leaving the clip at its next position.
    assert!(mixer.next_frame(None).iter().all(|&sample| sample > 4500 && sample < 6000));
}
