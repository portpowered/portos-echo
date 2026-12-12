//! T1: lip sync from the production hand-off (`Mouth::wrote`) on a paused
//! clock. The screen is a recording sink: taking, stalled, busy or absent.
use crate::{bridge_codex::ReplyAudio, bridge_world::Controller, reply_fixture::ReplyFixture};
use echo_bridge_world::bridge_pacing::reply_lips::{LipSink, Lips};
use echo_screen_contract::mouth::{MouthBatch, MouthSample, MouthVowel};
use echo_sub_pacer::LipStats;
use std::future::Future;
use std::sync::{Arc, Mutex};
use tokio::time::{Duration, advance};

async fn scope<F: Future>(lips: Option<Lips>, work: F) -> F::Output {
    crate::bridge_world::scope(Controller::new(), lips, work).await
}

type Sent = Arc<Mutex<Vec<MouthBatch>>>;

/// A screen that asked for lip sync (or not) and takes batches (or not).
struct Screen {
    wanted: Option<bool>,
    takes: bool,
    sent: Sent,
}

impl LipSink for Screen {
    fn wanted(&self) -> Option<bool> {
        self.wanted
    }

    fn send(&self, sent_ms: u64, samples: &[MouthSample]) -> usize {
        self.sent.lock().unwrap().push(MouthBatch {
            sent_ms,
            samples: samples.to_vec(),
        });
        usize::from(self.takes)
    }
}

fn lips(wanted: Option<bool>, takes: bool, delay_ms: u64) -> (Lips, Sent) {
    let sent = Sent::default();
    let screen = Screen {
        wanted,
        takes,
        sent: sent.clone(),
    };
    (Lips::new(Box::new(screen), Duration::from_millis(delay_ms)), sent)
}

/// 20 ms of a 444 Hz square wave at `level`, or silence at 0.
fn frame(level: i16) -> Vec<u8> {
    (0..480)
        .flat_map(|sample| if (sample / 27) % 2 == 0 { level } else { -level }.to_le_bytes())
        .collect()
}

/// (sent, [(due, open)]) of every batch, in milliseconds on the lips' clock.
fn timeline(sent: &Sent) -> Vec<(u64, Vec<(u64, u8)>)> {
    let sent = sent.lock().unwrap();
    sent.iter()
        .map(|batch| {
            let samples = batch.samples.iter().map(|sample| (sample.at_ms, sample.open));
            (batch.sent_ms, samples.collect())
        })
        .collect()
}

/// Hand `levels` to the Echo one frame every 20 ms, as the pacer does.
async fn speak(mouth: &mut ReplyAudio, levels: &[i16]) {
    for level in levels {
        mouth.test_handoff(&frame(*level));
        advance(Duration::from_millis(20)).await;
    }
}

#[tokio::test(start_paused = true)]
async fn lip_samples_are_stamped_hand_off_plus_the_configured_delay() {
    let (lips, sent) = lips(Some(true), true, 200);
    let stats = scope(Some(lips), async {
        advance(Duration::from_secs(1)).await;
        let mut mouth = ReplyAudio::mouth_fixture();
        // Silence before the voice sends nothing.
        speak(&mut mouth, &[0; 5]).await;
        assert_eq!(timeline(&sent), []);
        // Seven loud frames from 1100 ms, then the voice stops.
        speak(&mut mouth, &[8000; 7]).await;
        speak(&mut mouth, &[0; 6]).await;
        mouth.settle().lip_stats
    })
    .await;
    // Each frame is heard 200 ms after its hand-off. Five samples leave with
    // the fifth frame; the sample that shuts the mouth leaves at once, and
    // the silence after it sends nothing.
    assert_eq!(
        timeline(&sent),
        [
            (1180, vec![(1300, 70), (1320, 91), (1340, 98), (1360, 100), (1380, 100)]),
            (1280, vec![(1400, 100), (1420, 100), (1440, 60), (1460, 20), (1480, 0)]),
        ]
    );
    let expected = LipStats {
        batches: 2,
        samples: 10,
        dropped: 0,
        publish_max_ms: 80,
        lead_min_ms: 120,
        late: 0,
    };
    assert_eq!(stats, expected);
}

#[tokio::test(start_paused = true)]
async fn a_burst_is_stamped_by_its_place_in_the_echo_queue_and_the_delay_is_configurable() {
    for (delay, size) in [(200, 5), (120, 3), (0, 1), (1000, 5)] {
        let (lips, sent) = lips(Some(true), true, delay);
        let stats = scope(Some(lips), async {
            advance(Duration::from_millis(500)).await;
            let mut mouth = ReplyAudio::mouth_fixture();
            // The pacer's opening credit: ten frames in one instant.
            for _ in 0..10 {
                mouth.test_handoff(&frame(8000));
            }
            // The reply ends mid-batch: settling sends what is pending.
            mouth.test_handoff(&frame(8000));
            mouth.settle().lip_stats
        })
        .await;
        let timeline = timeline(&sent);
        let due: Vec<u64> = timeline.iter().flat_map(|(_, samples)| samples).map(|s| s.0).collect();
        let expected: Vec<u64> = (0..11).map(|index| 500 + index * 20 + delay).collect();
        assert_eq!(due, expected, "delay {delay}");
        assert!(
            timeline
                .iter()
                .all(|(sent, samples)| *sent == 500 && samples.len() <= size)
        );
        assert_eq!(timeline[0].1.len(), size);
        assert_eq!((stats.samples, stats.publish_max_ms), (11, 0));
        assert_eq!(
            (stats.lead_min_ms, stats.late),
            (u32::try_from(delay).unwrap(), u32::from(delay == 0))
        );
    }
}

#[tokio::test(start_paused = true)]
async fn samples_already_heard_when_the_reply_settles_are_dropped_not_sent_late() {
    let (lips, sent) = lips(Some(true), true, 200);
    let stats = scope(Some(lips), async {
        let mut mouth = ReplyAudio::mouth_fixture();
        speak(&mut mouth, &[8000; 7]).await;
        // The reply settles after its last frame has played.
        advance(Duration::from_millis(400)).await;
        mouth.settle().lip_stats
    })
    .await;
    assert_eq!(timeline(&sent).len(), 1);
    assert_eq!((stats.batches, stats.samples, stats.late), (1, 5, 0));
}

#[tokio::test(start_paused = true)]
async fn lip_stats_include_the_final_delivery_receipt_then_clear() {
    let (lips, sent) = lips(Some(true), false, 200);
    scope(Some(lips), async {
        let mut mouth = ReplyAudio::mouth_fixture();
        speak(&mut mouth, &[8000; 2]).await;
        assert_eq!(timeline(&sent), []);
        let stats = mouth.settle().lip_stats;
        assert_eq!((stats.batches, stats.samples, stats.dropped), (1, 2, 1));
        assert_eq!(timeline(&sent), [(40, vec![(200, 70), (220, 91)])]);
        assert_eq!(mouth.settle().lip_stats, LipStats::default());
        assert_eq!(timeline(&sent).len(), 1);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_cut_drops_what_is_pending_and_shuts_the_mouth_now() {
    let (lips, sent) = lips(Some(true), true, 200);
    let stats = scope(Some(lips), async {
        advance(Duration::from_secs(1)).await;
        let mut mouth = ReplyAudio::mouth_fixture();
        // Five samples leave; two more are pending when the reply is cut.
        speak(&mut mouth, &[8000; 7]).await;
        mouth.reset(true).unwrap();
        mouth.settle().lip_stats
    })
    .await;
    let timeline = timeline(&sent);
    assert_eq!(timeline.len(), 2);
    assert_eq!(timeline[0].1.len(), 5);
    // The shut sample is due at the cut, before samples the page still holds.
    assert_eq!(timeline[1], (1140, vec![(1140, 0)]));
    assert_eq!((stats.batches, stats.samples, stats.late), (2, 6, 0));
}

#[tokio::test(start_paused = true)]
async fn samples_left_by_a_window_that_never_settled_do_not_leave_with_the_next_reply() {
    let (lips, sent) = lips(Some(true), true, 200);
    scope(Some(lips), async {
        let mut mouth = ReplyAudio::mouth_fixture();
        // Two samples stay pending: the reply ends without a settle.
        speak(&mut mouth, &[8000; 2]).await;
        advance(Duration::from_secs(60)).await;
        mouth.reset(false).unwrap();
        speak(&mut mouth, &[8000; 5]).await;
        mouth.settle().lip_stats
    })
    .await;
    let timeline = timeline(&sent);
    assert_eq!(timeline.len(), 1);
    assert!(timeline[0].1.iter().all(|(due, _)| *due >= 60_000), "{timeline:?}");
}

#[tokio::test(start_paused = true)]
async fn nothing_is_analysed_or_sent_for_a_screen_that_did_not_ask() {
    for wanted in [Some(false), None] {
        let (lips, sent) = lips(wanted, true, 200);
        let stats = scope(Some(lips), async {
            let mut mouth = ReplyAudio::mouth_fixture();
            speak(&mut mouth, &[8000; 20]).await;
            mouth.settle().lip_stats
        })
        .await;
        assert_eq!((timeline(&sent), stats), (vec![], LipStats::default()));
    }
    // Outside a scope the hand-off does nothing at all.
    let mut mouth = ReplyAudio::mouth_fixture();
    speak(&mut mouth, &[8000; 20]).await;
    assert_eq!(mouth.settle().lip_stats, LipStats::default());
}

/// The speaker's sink: the bytes it wrote to the device.
#[derive(Default)]
struct Wire(Mutex<Vec<Vec<u8>>>);

impl echo_link::ReplySink for Wire {
    fn send(&self, frame: Vec<u8>) -> impl Future<Output = Result<(), echo_link::Error>> + Send {
        self.0.lock().unwrap().push(frame);
        std::future::ready(Ok(()))
    }
}

/// A screen that takes every sample it is sent.
struct Samples(Arc<Mutex<Vec<MouthSample>>>);

impl LipSink for Samples {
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
    const SAMPLES: usize = 480;
    let screen = Arc::new(Mutex::new(Vec::new()));
    let lips = Lips::new(Box::new(Samples(screen.clone())), Duration::ZERO);
    Box::pin(scope(Some(lips), async {
        let speaker = crate::bridge_speaker::Speaker::default();
        let sink = Wire::default();
        speaker.clip_fixture(&[8000; 2 * SAMPLES], 1.0);
        let mut mouth = ReplyAudio::mouth_fixture();
        let clean: echo_core_api::ReplyFrame = (0..SAMPLES)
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
    }))
    .await;
}
