use super::{
    Speaker,
    mixer::{Decoded, Mixer, SAMPLES, Source},
};
use std::io::Write as _;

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
fn alarm_loops_until_stopped() {
    let mut mixer = Mixer::default();
    let alarm = mixer.add(Source::Alarm);
    let first = mixer.next_frame(None);
    assert_ne!(first, [0; SAMPLES]);
    for _ in 1..25 {
        assert_ne!(mixer.next_frame(None), [0; SAMPLES]);
    }
    for _ in 0..25 {
        assert_eq!(mixer.next_frame(None), [0; SAMPLES]);
    }
    assert_eq!(mixer.next_frame(None), first);
    clip(&mut mixer, &[2000; 2 * SAMPLES], 0.5);
    mixer.stop(Some(alarm));
    assert_eq!(mixer.next_frame(None), [1000; SAMPLES]);
    mixer.stop(None);
    assert_eq!(mixer.next_frame(Some(&[100; SAMPLES])), [100; SAMPLES]);
}

#[test]
fn decode_refuses_oversize() {
    use super::clip::{ClipError, DURATION, LIMIT, check_size, decode};
    assert_eq!(check_size(LIMIT), Ok(()));
    assert_eq!(
        decode(&vec![0; 11 * 1024 * 1024], DURATION).err(),
        Some(ClipError::TooLarge)
    );
    // The header's frame count refuses a clip one second over the ten-minute cap.
    assert_eq!(DURATION, std::time::Duration::from_secs(600));
    let long = super::alarm::wav(&vec![0; 601 * 1000], 1000);
    assert_eq!(decode(&long, DURATION).err(), Some(ClipError::TooLong));
    // The same boundary under a 30 s cap: a clip of exactly the cap decodes whole,
    // one sample more is refused. Like a ten-minute clip, its resampling phase
    // (input samples times 24 kHz) passes 32 bits.
    let cap = std::time::Duration::from_secs(30);
    let exact = super::alarm::wav(&vec![0; 30 * 8000], 8000);
    assert_eq!(decode(&exact, cap).unwrap().pcm.len(), 30 * 24_000);
    let over = super::alarm::wav(&vec![0; 30 * 8000 + 1], 8000);
    assert_eq!(decode(&over, cap).err(), Some(ClipError::TooLong));
}

#[test]
fn play_audio_path_outside_roots_refused() {
    use super::{clip::ClipError, intake};
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    for name in ["media", "workspace"] {
        std::fs::create_dir(root.join(name)).unwrap();
        std::fs::write(root.join(name).join(format!("{name}.wav")), name).unwrap();
    }
    let outside = root.join("outside.wav");
    std::fs::write(&outside, b"outside").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("media/escape.wav")).unwrap();
    std::os::unix::fs::symlink(root, root.join("workspace/escape-dir")).unwrap();
    for path in [
        "../outside.wav",
        "escape.wav",
        "escape-dir/outside.wav",
        outside.to_str().unwrap(),
    ] {
        assert_eq!(intake::read(root, path), Err(ClipError::InvalidArguments));
    }
    for name in ["media", "workspace"] {
        assert_eq!(intake::read(root, &format!("{name}.wav")).unwrap(), name.as_bytes());
    }
    std::fs::write(root.join("workspace/media.wav"), b"ambiguous").unwrap();
    assert_eq!(intake::read(root, "media.wav"), Err(ClipError::InvalidArguments));
    assert_eq!(
        intake::read(root, root.join("media/media.wav").to_str().unwrap()).unwrap(),
        b"media"
    );
}

#[test]
fn wav_voice_rate_and_partial_tail() {
    use super::clip::{DURATION, decode};
    let pcm = [1800; SAMPLES + 5];
    let decoded = decode(&super::alarm::wav(&pcm, 24_000), DURATION).unwrap();
    assert_eq!(&*decoded.pcm, &pcm);
    let mut mixer = Mixer::default();
    mixer.add(Source::Clip(decoded));
    assert_eq!(mixer.next_frame(None), [1800; SAMPLES]);
    let mut tail = [0; SAMPLES];
    tail[..5].fill(1800);
    assert_eq!(mixer.next_frame(None), tail);
    assert_eq!(mixer.next_frame(None), [0; SAMPLES]);
    let decoded = decode(&super::alarm::wav(&[1500; 4410], 44_100), DURATION).unwrap();
    assert_eq!(decoded.pcm.len(), 2400);
    assert!(decoded.pcm[400..2000].iter().all(|sample| sample.abs_diff(1500) <= 1));
}

#[test]
fn warmed_mixer_core_does_not_allocate() {
    let mut mixer = Mixer::default();
    mixer.add(Source::Alarm);
    let voice = [1600; SAMPLES];
    std::hint::black_box(mixer.next_frame(Some(&voice)));
    let counts = allocation_counter::measure(|| {
        for _ in 0..100 {
            std::hint::black_box(mixer.next_frame(Some(&voice)));
        }
    });
    assert_eq!(counts.count_total, 0);
    writeln!(std::io::stdout(), "ALLOC warmed_mixer core={}", counts.count_total).unwrap();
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
    clip(&mut mixer, &vec![4000; 18 * SAMPLES], 1.0);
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
    fn send(&self, frame: Vec<u8>) -> impl Future<Output = Result<(), echo_link::Error>> + Send {
        self.0.lock().unwrap().push(frame);
        std::future::ready(Ok(()))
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
            .flat_map(|sample| {
                if (sample / 27).is_multiple_of(2) {
                    1500_i16
                } else {
                    -1500
                }
                .to_le_bytes()
            })
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        mouth.push_pcm(&clean);
        let pending = mouth.stage(false).await.unwrap();
        assert!(speaker.write_reply(&sink, &pending).await.unwrap());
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

#[tokio::test]
async fn reply_without_clip_leaves_pcm_unchanged_and_reports_zero_ducked_frames() {
    let speaker = Speaker::default();
    let sink = Wire::default();
    let clean = [42; SAMPLES * 2];
    let ducked = speaker.write_reply(&sink, &clean).await.unwrap();
    assert_eq!(u64::from(ducked), 0);
    assert_eq!(sink.0.lock().unwrap().as_slice(), [clean]);
}

#[tokio::test(start_paused = true)]
async fn replacement_waits_for_the_cut_owner() {
    let observer = Observer::default();
    let client = FakeConnector::new(observer.clone()).connect().await.unwrap();
    let speaker = Speaker::default();
    let mut pcm = [4000; 2 * SAMPLES];
    pcm[SAMPLES..].fill(6000);
    clip(&mut speaker.mixer(), &pcm, 1.0);
    let budget = Duration::from_secs(2);
    let output = speaker.claim(&client).await;
    let (sink, source) = super::channel(&client);
    let mut playback = Box::pin(output.play(source, budget));
    assert_pending(playback.as_mut()).await;
    let reply = super::wire_bytes(&[1000; SAMPLES]).try_into().unwrap();
    assert!(speaker.write_reply(&sink, &reply).await.unwrap());
    assert_pending(playback.as_mut()).await;
    assert_eq!(super::cut(&client).await.unwrap().dropped_frames, 0);

    let replacement = speaker.claim(&client);
    tokio::pin!(replacement);
    assert_pending(replacement.as_mut()).await;
    observer.finish(Ok(()));
    assert_eq!(playback.await, Ok(PlayOutcome::Cut));
    drop(output);
    let output = replacement.await;
    let (next_sink, source) = super::channel(&client);
    let mut playback = Box::pin(output.play(source, budget));
    assert_pending(playback.as_mut()).await;
    speaker.write_bed(&next_sink).await.unwrap();
    drop(next_sink);
    assert_pending(playback.as_mut()).await;
    observer.finish(Ok(()));
    assert_eq!(playback.await, Ok(PlayOutcome::Played));

    assert_eq!(
        observer.commands(),
        [
            Command::Connect,
            Command::Start(crate::bridge_audio::format(24_000), budget),
            Command::Frame(super::wire_bytes(&[4001; SAMPLES])),
            Command::Cut(0),
            Command::Stop,
            Command::Start(crate::bridge_audio::format(24_000), budget),
            Command::Frame(super::wire_bytes(&[4802; SAMPLES])),
            Command::Stop,
        ]
    );
}

async fn assert_pending(mut future: std::pin::Pin<&mut impl Future>) {
    poll_fn(|cx| {
        assert!(future.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn idle_clip_opens_own_run() {
    let observer = Observer::default();
    let client = FakeConnector::new(observer.clone()).connect().await.unwrap();
    Speaker::scope(async {
        let speaker = Speaker::current();
        let home = tempfile::tempdir().unwrap();
        let media = home.path().join("media");
        std::fs::create_dir(&media).unwrap();
        let mut pcm = [900; 2 * SAMPLES];
        pcm[SAMPLES..].fill(1400);
        std::fs::write(media.join("tone.wav"), super::alarm::wav(&pcm, 24_000)).unwrap();
        let audio = super::tools::Audio::new(Some(home.path().into()), None);
        let result = audio
            .call("play_audio", &serde_json::json!({"path":"tone.wav"}))
            .await
            .unwrap();
        assert!(!result.is_error);
        assert!(result.content["clip_id"].as_str().unwrap().starts_with("clip-"));
        let played = async {
            while observer.commands().last() != Some(&Command::Stop) {
                tokio::time::sleep(super::FRAME_DURATION).await;
            }
            observer.finish(Ok(()));
            Ok(())
        };
        Speaker::idle_scope(&client, played).await.unwrap();
        assert!(!speaker.has_bed());
        let commands = observer.commands();
        assert_eq!(commands.len(), 5);
        assert!(matches!(commands[1], Command::Start(format, _) if format == crate::bridge_audio::format(24_000)));
        assert_eq!(commands[2], Command::Frame(super::wire_bytes(&[900; SAMPLES])));
        assert_eq!(commands[3], Command::Frame(super::wire_bytes(&[1400; SAMPLES])));
        assert_eq!(commands[4], Command::Stop);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn disconnected_idle_owner_clears_clips_and_allows_a_fresh_admission() {
    let observer = Observer::default();
    let client = FakeConnector::new(observer.clone()).connect().await.unwrap();
    Speaker::scope(async {
        let speaker = Speaker::current();
        let old = speaker
            .admit(
                Decoded {
                    pcm: Arc::from([1800; SAMPLES]),
                    looping: true,
                    gain: 1.0,
                },
                None,
            )
            .unwrap();
        let disconnected = async {
            while !observer
                .commands()
                .iter()
                .any(|command| matches!(command, Command::Frame(_)))
            {
                tokio::time::sleep(super::FRAME_DURATION).await;
            }
            observer.finish(Err(echo_link::Error::Closed));
            std::future::pending::<Result<(), crate::Error>>().await
        };
        assert_eq!(
            Speaker::idle_scope(&client, disconnected).await,
            Err(crate::Error::Wyoming)
        );
        assert_eq!(speaker.mixer().clip_count(), 0);
        let next = speaker
            .admit(
                Decoded {
                    pcm: Arc::from([1234; SAMPLES]),
                    looping: false,
                    gain: 1.0,
                },
                None,
            )
            .unwrap();
        assert_ne!(old, next);
        assert_eq!(speaker.mixer().next_frame(None), [1234; SAMPLES]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn audio_tools_validate_and_refuse_full_admission_without_stale_sources() {
    use serde_json::json;
    Speaker::scope(async {
        let speaker = Speaker::current();
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join("media")).unwrap();
        std::fs::write(
            home.path().join("media/valid.wav"),
            super::alarm::wav(&[1600; SAMPLES], 24_000),
        )
        .unwrap();
        std::fs::write(home.path().join("media/invalid.wav"), b"invalid").unwrap();
        let audio = super::tools::Audio::new(Some(home.path().into()), None);
        for args in [
            json!({}),
            json!({"path":"valid.wav","url":"https://localhost/a"}),
            json!({"url":"http://localhost/a"}),
            json!({"path":"valid.wav","loop":null}),
            json!({"path":"valid.wav","volume":1.01}),
            json!({"path":"valid.wav","volume":"1"}),
            json!({"path":"valid.wav","unknown":true}),
        ] {
            let result = audio.call("play_audio", &args).await.unwrap();
            assert!(result.is_error);
            assert_eq!(result.content, json!({"error":"invalid_arguments"}));
            assert_eq!(speaker.mixer().clip_count(), 0);
        }
        let bad = audio.call("play_audio", &json!({"path":"invalid.wav"})).await.unwrap();
        assert!(bad.is_error);
        assert_eq!(bad.content, json!({"error":"decode_failed"}));
        let silent = audio
            .call("play_audio", &json!({"path":"valid.wav","volume":0}))
            .await
            .unwrap();
        assert_eq!(speaker.mixer().next_frame(None), [0; SAMPLES]);
        let full = audio
            .call("play_audio", &json!({"path":"valid.wav","volume":1,"loop":true}))
            .await
            .unwrap();
        assert_ne!(full.content["clip_id"], silent.content["clip_id"]);
        assert_eq!(speaker.mixer().next_frame(None), [1600; SAMPLES]);
        assert_eq!(speaker.mixer().next_frame(None), [1600; SAMPLES]);
        let old = audio.call("stop_audio", &silent.content).await.unwrap();
        assert_eq!(old.content, json!({}));
        assert_eq!(speaker.mixer().clip_count(), 1);
        let loading = speaker.loading.0.acquire_many(2).await.unwrap();
        let refused = audio.call("play_audio", &json!({"path":"valid.wav"})).await.unwrap();
        assert_eq!(refused.content, json!({"error":"busy"}));
        drop(loading);
        let _ = audio.call("stop_audio", &json!({})).await.unwrap();
        let next = audio.call("play_audio", &json!({"path":"valid.wav"})).await.unwrap();
        assert_ne!(next.content["clip_id"], full.content["clip_id"]);
        assert_eq!(speaker.mixer().next_frame(None), [1600; SAMPLES]);
        assert_eq!(speaker.mixer().next_frame(None), [0; SAMPLES]);
    })
    .await;
}
