use super::{
    Speaker,
    mixer::{Decoded, Mixer, SAMPLES, Source},
};

fn clip(mixer: &mut Mixer, pcm: &[i16], gain: f32) {
    mixer.add(Source::Clip(Decoded {
        pcm: pcm.into(),
        looping: false,
        gain,
    }));
}

#[test]
fn clip_alone_plays_at_gain() {
    let mut mixer = Mixer::default();
    clip(&mut mixer, &[2000; SAMPLES], 0.5);
    assert_eq!(mixer.next_frame(None), [1000; SAMPLES]);
}

#[test]
fn reply_ducks_clip_minus_12db() {
    let mut mixer = Mixer::default();
    clip(&mut mixer, &[4000; 3 * SAMPLES], 1.0);
    let reply = [1000; SAMPLES];
    mixer.next_frame(Some(&reply));
    mixer.next_frame(Some(&reply));
    assert!(
        mixer
            .next_frame(Some(&reply))
            .iter()
            .all(|&sample| sample.abs_diff(2004) <= 1)
    );
}

#[test]
fn release_returns_in_300ms() {
    let mut mixer = Mixer::default();
    clip(&mut mixer, &[4000; 18 * SAMPLES], 1.0);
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
        clip(&mut mixer, &[value; SAMPLES], 1.0);
        assert!(
            mixer
                .next_frame(Some(&[value; SAMPLES]))
                .iter()
                .all(|&sample| { sample.signum() == value.signum() && sample.unsigned_abs() < 32767 })
        );
    }
}

#[test]
fn barge_drops_reply_keeps_clip() {
    let mut mixer = Mixer::default();
    let mut pcm = [4000; 2 * SAMPLES];
    pcm[SAMPLES..].fill(6000);
    clip(&mut mixer, &pcm, 1.0);
    mixer.next_frame(Some(&[1000; SAMPLES]));
    // Barge clears the reply input, leaving the clip at its next position.
    assert_eq!(mixer.next_frame(None), [4802; SAMPLES]);
}

use crate::bridge_codex::ReplyAudio;
use crate::bridge_runtime::bridge_pacing::reply_lips::{LipSink, Lips};
use echo_core_api::ReplyFrame;
use echo_link::{
    LinkConnector, PlayOutcome, ReplySink,
    fake::{Command, FakeConnector, Observer},
};
use echo_screen_contract::mouth::{MouthSample, MouthVowel};
use std::{
    future::poll_fn,
    sync::{Arc, Mutex},
    task::Poll,
    time::Duration,
};

#[derive(Default)]
struct Wire(Mutex<Vec<Vec<u8>>>);

impl ReplySink for Wire {
    async fn send(&self, frame: Vec<u8>) -> Result<(), echo_link::Error> {
        self.0.lock().unwrap().push(frame);
        Ok(())
    }
}

struct Screen(Arc<Mutex<Vec<MouthSample>>>);

impl LipSink for Screen {
    fn wanted(&self) -> Option<bool> {
        Some(true)
    }

    fn send(&self, _: u64, samples: &[MouthSample]) -> usize {
        self.0.lock().unwrap().extend_from_slice(samples);
        1
    }
}

#[tokio::test(start_paused = true)]
async fn lips_measure_reply_only() {
    let screen = Arc::new(Mutex::new(Vec::new()));
    let lips = Lips::new(Box::new(Screen(screen.clone())), Duration::ZERO);
    crate::bridge_world::scope(crate::bridge_world::Controller::new(), Some(lips), async {
        let speaker = Speaker::default();
        let sink = Wire::default();
        clip(&mut speaker.mixer(), &[8000; 2 * SAMPLES], 1.0);
        let mut mouth = ReplyAudio::mouth_fixture();
        let clean: ReplyFrame = (0..SAMPLES)
            .flat_map(|sample| if (sample / 27) % 2 == 0 { 1500_i16 } else { -1500 }.to_le_bytes())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        mouth.push_pcm(&clean);
        let pending = mouth.stage(false).await.unwrap();
        speaker.write_reply(&sink, &pending).await.unwrap();
        mouth.handed();

        assert_eq!(pending, clean);
        let wire = sink.0.lock().unwrap();
        assert_eq!(wire.len(), 1);
        let mixed = wire[0].as_chunks::<2>().0;
        assert_eq!(
            (mixed.len(), i16::from_le_bytes(mixed[0]), i16::from_le_bytes(mixed[27])),
            (480, 7503, 4503)
        );
        let samples = screen.lock().unwrap();
        assert_eq!(samples.len(), 1);
        assert_eq!((samples[0].open, samples[0].vowel), (35, MouthVowel::None));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn replacement_waits_for_the_cut_owner() {
    let observer = Observer::default();
    let client = FakeConnector::new(observer.clone()).connect().await.unwrap();
    let speaker = Speaker::default();
    let budget = Duration::from_secs(2);
    let output = speaker.claim().await;
    let (_sink, source) = super::channel(&client);
    let mut playback = Box::pin(output.play(&client, source, budget));
    poll_fn(|cx| {
        assert!(playback.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
    assert_eq!(super::cut(&client).await.unwrap().dropped_frames, 0);

    let replacement = speaker.claim();
    tokio::pin!(replacement);
    poll_fn(|cx| {
        assert!(replacement.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
    observer.finish(Ok(()));
    assert_eq!(playback.await, Ok(PlayOutcome::Cut));
    drop(output);
    let _replacement = replacement.await;
    assert_eq!(
        observer.commands(),
        [
            Command::Connect,
            Command::Start(crate::bridge_audio::format(24_000), budget),
            Command::Cut(0),
            Command::Stop
        ]
    );
}
