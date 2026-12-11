use super::*;
use echo_core_api::{Clock, Command, PacerCommand, PacerVoice, PacerVowel, PausedClock, SeededRng, World};
use std::{io::Write, time::UNIX_EPOCH};

struct Empty;

impl Subsystem for Empty {
    type State = ();
    const INPUTS: &'static [EventKind] = &[];
    const OUTPUTS: &'static [CommandKind] = &[];

    fn on_event((): &mut (), _: &mut Event, _: Now, _: &mut Commands) {}
    fn next_deadline((): &()) -> Option<Duration> {
        None
    }
    fn check((): &()) -> Result<(), Broken> {
        Ok(())
    }
}

type TestWorld = World<Empty, Pacer, Empty, Empty, Empty, PausedClock, SeededRng>;

fn world() -> TestWorld {
    World {
        device: (),
        pacer: State::default(),
        portos: (),
        timers: (),
        trace: (),
        clock: PausedClock::new(UNIX_EPOCH),
        rng: SeededRng::new(101),
    }
}

fn step(world: &mut TestWorld, event: PacerEvent) -> PacerCommands {
    let mut commands = Commands::default();
    world.step(&mut Event::Pacer(event), &mut commands);
    commands.take_pacer()
}

fn open(world: &mut TestWorld, lead_ms: u16, adaptive: bool) {
    step(world, PacerEvent::RunOpened { lead_ms, adaptive });
}

fn frame(marker: u16) -> ReplyFrame {
    let mut frame = [0; 960];
    frame.as_chunks_mut::<2>().0.fill(marker.to_le_bytes());
    frame
}

fn push(world: &mut TestWorld, scratch: Box<ReplyFrame>) -> Box<ReplyFrame> {
    let mut event = Event::Pacer(PacerEvent::PcmPushed(scratch));
    world.step(&mut event, &mut Commands::default());
    let scratch = match event {
        Event::Pacer(PacerEvent::PcmPushed(scratch)) => Some(scratch),
        _ => None,
    };
    scratch.unwrap()
}

fn offer(world: &mut TestWorld) -> PacerCommands {
    step(world, PacerEvent::Offer { allow_fade: false })
}

fn handed(world: &mut TestWorld) {
    step(world, PacerEvent::FrameHanded { screen_wanted: None });
}

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

#[test]
fn pacer_ring_300_keeps_capacity_and_matches_old_release_clock() {
    let mut world = world();
    let storage = world.pacer.queue.storage();
    open(&mut world, 200, false);
    let mut scratch = check_overflow(&mut world);
    step(&mut world, PacerEvent::ReplyOpened);
    assert_eq!(world.pacer.queue.storage(), storage);
    assert_eq!(world.pacer.dropped(), 0);
    let start = world.clock.now().monotonic;
    for marker in 0..300 {
        *scratch = frame(marker);
        scratch = push(&mut world, scratch);
        assert_eq!(release(&mut world), frame(marker));
        // The old ClockPacer sent frame k at start + 20 ms * (k + 1) - lead,
        // using the same opening credit for every frame whose offset is zero.
        let expected = ms((20 * (u64::from(marker) + 1)).saturating_sub(200));
        let elapsed = world.clock.now().monotonic.checked_sub(start).unwrap();
        assert_eq!(elapsed, expected, "frame {marker}");
        assert_eq!(world.pacer.queue.storage(), storage);
    }
    step(&mut world, PacerEvent::RunClosed);
    assert_eq!(world.pacer.queue.storage(), storage);
    assert!(world.pacer.quiescent());
    writeln!(
        std::io::stdout().lock(),
        "pacer ring capacity=128 pushes=300 evictions=172 retained=128 release_offsets=300"
    )
    .unwrap();
}

fn check_overflow(world: &mut TestWorld) -> Box<ReplyFrame> {
    let storage = world.pacer.queue.storage();
    let mut scratch = Box::new([0; 960]);
    let scratch_ptr = std::ptr::from_ref(scratch.as_ref());
    for marker in 0..300 {
        *scratch = frame(marker);
        scratch = push(world, scratch);
        assert_eq!(world.pacer.queue.storage(), storage);
        assert_eq!(std::ptr::from_ref(scratch.as_ref()), scratch_ptr);
    }
    assert_eq!(
        (storage.0, world.pacer.view().depth, world.pacer.dropped()),
        (128, 128, 172)
    );
    step(world, PacerEvent::InputFinished);
    for marker in 172..300 {
        assert_eq!(release(world), frame(marker));
        assert_eq!(world.pacer.queue.storage(), storage);
    }
    assert_eq!(world.pacer.view().depth, 0);
    scratch
}

fn release(world: &mut TestWorld) -> ReplyFrame {
    let mut commands = offer(world);
    if commands.notification().is_none() {
        let due = Pacer::next_deadline(&world.pacer).unwrap();
        let delay = due.checked_sub(world.clock.now().monotonic).unwrap();
        world.clock.advance(delay);
        commands = step(world, PacerEvent::Tick);
    }
    assert!(matches!(
        commands.notification(),
        Some(Command::Pacer(PacerCommand::WriteFrame))
    ));
    let frame = commands.take_frame().unwrap();
    handed(world);
    frame
}

#[test]
fn seeded_pacer_world_diff() {
    let mut world = world();
    world.check().unwrap();
    world.pacer.queue.corrupt_depth(REPLY_CAPACITY + 1);
    let diff = world.check().unwrap_err();
    let rendered = format!("{}: expected {}, actual {}", diff.field, diff.expected, diff.actual);
    assert_eq!(rendered, "pacer.reply_depth: expected 0..=128, actual out of range");
    writeln!(std::io::stdout().lock(), "World diff: {rendered}").unwrap();
    world.pacer.queue.corrupt_depth(0);
    world.check().unwrap();
}

#[test]
fn pacer_cut_discards_a_staged_and_a_queued_frame_then_accepts_receipt() {
    let mut world = world();
    open(&mut world, 200, false);
    push(&mut world, Box::new(frame(1)));
    push(&mut world, Box::new(frame(2)));
    assert_eq!(offer(&mut world).take_frame(), Some(frame(1)));
    assert!(step(&mut world, PacerEvent::Played).notification().is_none());
    assert_eq!(world.pacer.view().depth, 1);
    step(&mut world, PacerEvent::Cut);
    assert_eq!(world.pacer.view(), PacerView::default());
    assert!(offer(&mut world).take_frame().is_none());
    assert!(step(&mut world, PacerEvent::Tick).take_frame().is_none());
    assert!(matches!(
        step(&mut world, PacerEvent::Played).notification(),
        Some(Command::Pacer(PacerCommand::PlayoutFinished))
    ));
    step(&mut world, PacerEvent::ReplyOpened);
    push(&mut world, Box::new(frame(3)));
    assert_eq!(release(&mut world), frame(3));
    assert_eq!(world.pacer.view().last_frame_at, Some(Duration::ZERO));
}

#[test]
fn pacer_playout_prime_survives_reoffers_and_flushes_without_waiting() {
    let mut world = world();
    open(&mut world, 60, true);
    push(&mut world, Box::new(frame(1)));
    push(&mut world, Box::new(frame(2)));
    for _ in 0..3 {
        assert!(offer(&mut world).take_frame().is_none());
        assert_eq!(Pacer::next_deadline(&world.pacer), Some(ms(60)));
        world.clock.advance(ms(10));
    }
    assert_eq!(world.pacer.view().depth, 2);
    assert_eq!(release(&mut world), frame(1));
    assert_eq!(world.clock.now().monotonic, ms(60));
    assert_eq!(release(&mut world), frame(2));
    assert_eq!(world.clock.now().monotonic, ms(60));

    // EOF releases an incomplete cushion on a dry restart.
    world.clock.advance(ms(1000));
    push(&mut world, Box::new(frame(3)));
    step(&mut world, PacerEvent::InputFinished);
    assert_eq!(release(&mut world), frame(3));
    assert_eq!(world.clock.now().monotonic, ms(1060));
    assert!(matches!(
        step(&mut world, PacerEvent::Played).notification(),
        Some(Command::Pacer(PacerCommand::PlayoutFinished))
    ));
}

#[test]
fn pacer_playout_restarts_a_dry_speaker_immediately_with_a_full_cushion() {
    let mut world = world();
    open(&mut world, 60, true);
    push(&mut world, Box::new(frame(1)));
    assert_eq!(release(&mut world), frame(1));
    assert_eq!(world.clock.now().monotonic, ms(60));

    world.clock.advance(ms(1000));
    for marker in 2..5 {
        push(&mut world, Box::new(frame(marker)));
    }
    for marker in 2..5 {
        assert_eq!(release(&mut world), frame(marker));
        assert_eq!(world.clock.now().monotonic, ms(1060));
    }
}

#[test]
fn pacer_playout_primes_the_native_cushion_on_first_arrival() {
    let mut world = world();
    open(&mut world, 200, true);
    step(&mut world, PacerEvent::PeerFrameArrived { audible: true });
    push(&mut world, Box::new(frame(1)));
    assert_eq!(world.pacer.target(), ms(300));
    assert!(offer(&mut world).take_frame().is_none());
    assert_eq!(Pacer::next_deadline(&world.pacer), Some(ms(300)));
    assert_eq!(release(&mut world), frame(1));
    assert_eq!(world.clock.now().monotonic, ms(300));
}

#[test]
fn pacer_mouth_tick_does_not_release_pending_pcm() {
    let mut world = world();
    open(&mut world, 0, false);
    push(&mut world, Box::new(frame(8000)));
    assert_eq!(release(&mut world), frame(8000));
    assert_eq!(world.pacer.mouth_due(), Some(ms(100)));

    push(&mut world, Box::new(frame(8001)));
    assert!(offer(&mut world).take_frame().is_none());
    assert_eq!(Pacer::next_deadline(&world.pacer), Some(ms(40)));
    world.clock.advance(ms(80));
    let mut out = Commands::default();
    world.tick_pacer(&mut out);
    let mut mouth = out.take_pacer();
    assert_eq!(mouth.take_frame(), None);
    assert!(matches!(
        mouth.notification(),
        Some(Command::Pacer(PacerCommand::MouthChanged(true)))
    ));
    assert_eq!(world.pacer.view().depth, 1);
    assert_eq!(Pacer::next_deadline(&world.pacer), Some(ms(40)));
    assert_eq!(step(&mut world, PacerEvent::Tick).take_frame(), Some(frame(8001)));
}

#[test]
fn pacer_playout_retargets_a_lead_bounded_floor_after_late_arrival() {
    let mut world = world();
    open(&mut world, 60, true);
    step(&mut world, PacerEvent::PeerFrameArrived { audible: false });
    world.clock.advance(Duration::from_secs(180));
    // After the startup estimate decays, a smooth arrival keeps the lead-bounded
    // floor. 160 ms of lateness plus the 40 ms margin lifts the target to 200 ms.
    step(&mut world, PacerEvent::PeerFrameArrived { audible: false });
    assert_eq!(world.pacer.target(), ms(60));
    world.clock.advance(ms(180));
    step(&mut world, PacerEvent::PeerFrameArrived { audible: false });
    assert_eq!(world.pacer.target(), ms(200));
}

#[test]
fn pacer_playout_skips_one_silent_frame_to_reduce_excess_cushion() {
    let mut world = world();
    open(&mut world, 200, true);
    for _ in 0..5 {
        push(&mut world, Box::new(frame(8000)));
    }
    for _ in 0..5 {
        assert_eq!(release(&mut world), frame(8000));
    }
    world.clock.advance(ms(120));
    push(&mut world, Box::new(frame(0)));
    for marker in 8001..=8007 {
        push(&mut world, Box::new(frame(marker)));
    }
    assert_eq!(release(&mut world), frame(8001));
    assert_eq!(world.pacer.view().depth, 6);
    let playout = world.pacer.playout();
    assert_eq!((playout.reprimes, playout.drained), (1, 1));
    step(&mut world, PacerEvent::ReplySettled);
    assert_eq!(world.pacer.playout(), Playout::default());
}

#[test]
fn pacer_position_counts_received_and_handed_frames_and_bumps_on_discard() {
    let mut world = world();
    step(&mut world, PacerEvent::ConfigureLips { delay: Some(ms(200)) });
    open(&mut world, 0, false);
    let opened = world.pacer.position().generation;
    for marker in 1..=3 {
        push(&mut world, Box::new(frame(marker)));
    }
    assert_eq!(release(&mut world), frame(1));
    let first = world.pacer.position();
    assert_eq!((first.generation, first.received, first.handed), (opened, 3, 1));
    assert!(first.heard_ms >= first.sent_ms + 200, "{first:?}");
    world.clock.advance(ms(20));
    assert_eq!(release(&mut world), frame(2));
    assert_eq!(world.pacer.position().handed, 2);
    assert!(world.pacer.position().sent_ms >= first.sent_ms + 20);
    step(&mut world, PacerEvent::Cut);
    let cut = world.pacer.position();
    assert_eq!((cut.generation, cut.received, cut.handed), (opened + 1, 3, 2));
    step(&mut world, PacerEvent::RemoteEnd);
    step(&mut world, PacerEvent::RunClosed);
    assert_eq!(world.pacer.position().generation, opened + 3);
}

#[derive(Clone, Copy, Debug)]
enum InputStep {
    ReplyOpened,
    PcmPushed,
    Played,
    InputFinished,
    Cut,
}

impl InputStep {
    fn apply(self, world: &mut TestWorld, scratch: Box<ReplyFrame>) -> Box<ReplyFrame> {
        let event = match self {
            Self::ReplyOpened => PacerEvent::ReplyOpened,
            Self::PcmPushed => return push(world, scratch),
            Self::Played => PacerEvent::Played,
            Self::InputFinished => PacerEvent::InputFinished,
            Self::Cut => PacerEvent::Cut,
        };
        step(world, event);
        scratch
    }
}

#[test]
fn every_sequence_up_to_n_keeps_check() {
    use InputStep::{Cut, InputFinished, PcmPushed, Played, ReplyOpened};
    const N: u32 = 6;
    let alphabet = [ReplyOpened, PcmPushed, Played, InputFinished, Cut];
    let mut count = 0;
    let mut world = world();
    let mut scratch = Box::new(frame(1));
    for length in 0..=N {
        for mut encoded in 0..alphabet.len().pow(length) {
            let mut history = [Cut; N as usize];
            let history = &mut history[..length as usize];
            for action in history.iter_mut().rev() {
                *action = alphabet[encoded % alphabet.len()];
                encoded /= alphabet.len();
            }
            open(&mut world, 200, false);
            assert_eq!(world.check(), Ok(()));
            for (index, &action) in history.iter().enumerate() {
                scratch = action.apply(&mut world, scratch);
                assert_eq!(world.check(), Ok(()), "{:?}", &history[..=index]);
            }
            step(&mut world, PacerEvent::RunClosed);
            assert_eq!(world.check(), Ok(()), "{history:?} -> RunClosed");
            assert_eq!(
                (
                    world.pacer.view(),
                    world.pacer.staged.is_none(),
                    world.pacer.wait.is_none(),
                    world.pacer.quiescent()
                ),
                (PacerView::default(), true, true, true),
                "{history:?} -> RunClosed"
            );
            count += 1;
        }
    }
    assert_eq!(count, 19_531);
    writeln!(
        std::io::stdout().lock(),
        "pacer sequences={count} bound={N} depth=0 staged=None wait=None quiescent=true"
    )
    .unwrap();
}

/// Frame `index` of a 150 Hz sawtooth, loud enough to open the mouth.
fn sawtooth(index: usize) -> ReplyFrame {
    let mut frame = [0; 960];
    for (offset, sample) in frame.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let phase = i32::try_from((index * 480 + offset) % 160).unwrap();
        *sample = i16::try_from(phase * 150 - 12_000).unwrap().to_le_bytes();
    }
    frame
}

const VOICE: PacerVoice = PacerVoice {
    semitones: 12,
    formant_percent: 22,
    presence_db: 17,
};

/// The next frame written to the speaker, once it is due.
fn write(world: &mut TestWorld) -> ReplyFrame {
    let mut commands = offer(world);
    if commands.notification().is_none() {
        let due = Pacer::next_deadline(&world.pacer).unwrap();
        world.clock.advance(due.saturating_sub(world.clock.now().monotonic));
        commands = step(world, PacerEvent::Tick);
    }
    commands.take_frame().unwrap()
}

/// Push `frames` of the sawtooth, finish, and release everything: the
/// written frames and the mouth samples published, without their times.
fn speak(world: &mut TestWorld, frames: usize) -> (Vec<ReplyFrame>, Vec<(u8, PacerVowel)>) {
    step(world, PacerEvent::ConfigureLips { delay: Some(ms(200)) });
    open(world, 0, false);
    for index in 0..frames {
        push(world, Box::new(sawtooth(index)));
    }
    step(world, PacerEvent::InputFinished);
    let (mut written, mut mouth) = (Vec::new(), Vec::new());
    while world.pacer.view().depth > 0 {
        written.push(write(world));
        let mut commands = step(
            world,
            PacerEvent::FrameHanded {
                screen_wanted: Some(true),
            },
        );
        let batch = commands
            .take_lips()
            .into_iter()
            .flat_map(|batch| batch.samples)
            .flatten();
        mouth.extend(batch.map(|sample| (sample.open, sample.vowel)));
    }
    (written, mouth)
}

#[test]
fn pacer_voice_effects_the_speaker_and_leaves_the_lips_the_dry_voice() {
    let dry: Vec<ReplyFrame> = (0..20).map(sawtooth).collect();
    let (plain, plain_mouth) = speak(&mut world(), 20);
    assert_eq!(plain, dry);
    assert!(plain_mouth.iter().any(|(open, _)| *open > 50));

    let mut voiced = world();
    step(&mut voiced, PacerEvent::ConfigureVoice(Some(VOICE)));
    let (written, mouth) = speak(&mut voiced, 20);
    // The effect's three held frames play out as a tail, and the speaker gets
    // exactly what the effect makes of the reply.
    let mut effect = echo_audio::VoiceEffect::new(echo_audio::VoiceOptions {
        semitones: 12,
        formant_percent: 22,
        presence_db: 17,
    });
    let effected: Vec<ReplyFrame> = dry
        .iter()
        .chain(&[[0; 960]; 3])
        .map(|frame| {
            let samples: [i16; 480] =
                std::array::from_fn(|index| i16::from_le_bytes([frame[2 * index], frame[2 * index + 1]]));
            let mut out = [0_i16; 480];
            effect.process(&samples, &mut out);
            let mut bytes = [0; 960];
            for (pair, sample) in bytes.as_chunks_mut::<2>().0.iter_mut().zip(out) {
                *pair = sample.to_le_bytes();
            }
            bytes
        })
        .collect();
    assert_eq!(written, effected);
    assert_ne!(written[3..23], dry[..]);
    assert!(written[20..].iter().any(|frame| frame.iter().any(|byte| *byte != 0)));
    // The lips saw the dry reply, each frame when its sound was written.
    assert_eq!(mouth, plain_mouth);
    assert_eq!(voiced.pacer.position().handed, 20);

    // A cut drops what the effect held: the next reply starts from silence.
    step(&mut voiced, PacerEvent::Cut);
    step(&mut voiced, PacerEvent::ReplyOpened);
    push(&mut voiced, Box::new(sawtooth(0)));
    assert_eq!(write(&mut voiced), [0; 960]);
    handed(&mut voiced);
    step(&mut voiced, PacerEvent::ConfigureVoice(None));
    let (off, _) = speak(&mut voiced, 20);
    assert_eq!(off, dry);
}
