use super::*;
use echo_core_api::{Clock, Command, DeviceEvent, DeviceView, PausedClock};
use std::io::{self, Write};
use std::time::UNIX_EPOCH;

fn apply(state: &mut DeviceState, generation: u64, change: DeviceEvent) -> Option<DeviceView> {
    let mut out = Commands::default();
    Device::on_event(
        state,
        &mut Event::Device { generation, change },
        PausedClock::new(UNIX_EPOCH).now(),
        &mut out,
    );
    out.take().and_then(|command| {
        let Command::ApplyDeviceView {
            generation: published,
            view,
        } = command
        else {
            return None;
        };
        assert_eq!(published, generation);
        Some(view)
    })
}

#[test]
fn unmute_keeps_same_run_closed_to_pcm_until_next_wake() {
    let mut world = DeviceState::default();
    apply(&mut world, 1, DeviceEvent::Connected);
    apply(&mut world, 1, DeviceEvent::Registered { registered: true });
    assert!(apply(&mut world, 1, DeviceEvent::RunOpened).unwrap().capture_open);
    apply(&mut world, 1, DeviceEvent::MicMuteObserved { muted: true });
    let unmuted = apply(&mut world, 1, DeviceEvent::MicMuteObserved { muted: false }).unwrap();
    assert!(!unmuted.privacy.mic_muted);
    assert!(unmuted.privacy.mute_latched && unmuted.run_open && !unmuted.capture_open);
    let next = apply(&mut world, 1, DeviceEvent::RunOpened).unwrap();
    assert!(next.capture_open && !next.privacy.mute_latched);
    assert_eq!(Device::check(&world), Ok(()));
}

#[test]
fn retired_generation_cannot_close_capture_or_publish_speaker_state() {
    let mut world = DeviceState::default();
    apply(&mut world, 1, DeviceEvent::Connected);
    apply(
        &mut world,
        1,
        DeviceEvent::SpeakerObserved {
            volume: Some(63),
            muted: Some(false),
        },
    );
    apply(&mut world, 1, DeviceEvent::Disconnected);
    let connected = apply(&mut world, 2, DeviceEvent::Connected).unwrap();
    assert_eq!(
        connected,
        DeviceView {
            link: LinkState::Connected,
            ..DeviceView::default()
        }
    );
    apply(&mut world, 2, DeviceEvent::Registered { registered: true });
    let wake = apply(&mut world, 2, DeviceEvent::RunOpened).unwrap();
    assert_eq!(apply(&mut world, 1, DeviceEvent::Disconnected), None);
    assert_eq!(
        apply(
            &mut world,
            1,
            DeviceEvent::SpeakerObserved {
                volume: Some(63),
                muted: Some(false)
            }
        ),
        None
    );
    assert_eq!(world.current(), wake);
    assert_eq!(Device::check(&world), Ok(()));
}

#[test]
fn run_opened_while_paused_keeps_capture_closed() {
    let mut world = DeviceState::default();
    apply(&mut world, 1, DeviceEvent::Connected);
    apply(&mut world, 1, DeviceEvent::Registered { registered: false });
    let view = apply(&mut world, 1, DeviceEvent::RunOpened).unwrap();
    assert_eq!(view.link, LinkState::Paused);
    assert!(view.run_open);
    assert!(!view.privacy.mic_muted);
    assert!(
        !view.capture_open,
        "RunOpened while paused should keep capture closed, got {view:?}"
    );
    assert_eq!(Device::check(&world), Ok(()));
    writeln!(io::stdout().lock(), "Paused run opened: {view:?}").unwrap();
}

#[test]
fn unregistering_closes_capture() {
    let mut world = DeviceState::default();
    apply(&mut world, 1, DeviceEvent::Connected);
    apply(&mut world, 1, DeviceEvent::Registered { registered: true });
    let open = apply(&mut world, 1, DeviceEvent::RunOpened).unwrap();
    assert!(open.capture_open);
    let paused = apply(&mut world, 1, DeviceEvent::Registered { registered: false }).unwrap();
    assert_eq!(paused.link, LinkState::Paused);
    assert!(
        !paused.capture_open,
        "Unregistering should close capture, got {paused:?}"
    );
    assert_eq!(Device::check(&world), Ok(()));
    writeln!(
        io::stdout().lock(),
        "Unregistering: capture_open {} -> {}",
        open.capture_open,
        paused.capture_open
    )
    .unwrap();
}

#[test]
fn capture_changed_open_is_refused_when_muted_latched_paused_or_without_a_run() {
    use DeviceEvent::{CaptureChanged, MicMuteObserved, Registered, RunOpened};

    let cases: [(&str, &[DeviceEvent]); 4] = [
        (
            "muted",
            &[
                Registered { registered: true },
                RunOpened,
                MicMuteObserved { muted: true },
            ],
        ),
        (
            "latched",
            &[
                Registered { registered: true },
                RunOpened,
                MicMuteObserved { muted: true },
                MicMuteObserved { muted: false },
            ],
        ),
        (
            "paused",
            &[
                Registered { registered: true },
                RunOpened,
                Registered { registered: false },
            ],
        ),
        ("without a run", &[]),
    ];
    for (guard, events) in cases {
        let mut world = DeviceState::default();
        apply(&mut world, 1, DeviceEvent::Connected);
        for &event in events {
            apply(&mut world, 1, event);
        }
        let view = apply(&mut world, 1, CaptureChanged { open: true }).unwrap();
        assert!(
            !view.capture_open,
            "CaptureChanged while {guard} should keep capture closed, got {view:?}"
        );
        assert_eq!(Device::check(&world), Ok(()));
        writeln!(io::stdout().lock(), "CaptureChanged while {guard}: {view:?}").unwrap();
    }

    let mut world = DeviceState::default();
    apply(&mut world, 1, DeviceEvent::Connected);
    apply(&mut world, 1, Registered { registered: true });
    apply(&mut world, 1, RunOpened);
    let closed = apply(&mut world, 1, CaptureChanged { open: false }).unwrap();
    assert!(!closed.capture_open);
    assert_eq!(Device::check(&world), Ok(()));
    let opened = apply(&mut world, 1, CaptureChanged { open: true }).unwrap();
    assert!(opened.capture_open);
    assert_eq!(Device::check(&world), Ok(()));
    writeln!(
        io::stdout().lock(),
        "Eligible CaptureChanged: capture_open {} -> {}",
        closed.capture_open,
        opened.capture_open
    )
    .unwrap();
}

#[test]
fn every_sequence_of_five_events_keeps_check() {
    use DeviceEvent::{CaptureChanged, Connected, Disconnected, MicMuteObserved, Registered, RunClosed, RunOpened};

    let events = [
        (Connected, "Connected"),
        (Disconnected, "Disconnected"),
        (Registered { registered: true }, "Registered { registered: true }"),
        (Registered { registered: false }, "Registered { registered: false }"),
        (RunOpened, "RunOpened"),
        (RunClosed, "RunClosed"),
        (CaptureChanged { open: true }, "CaptureChanged { open: true }"),
        (CaptureChanged { open: false }, "CaptureChanged { open: false }"),
        (MicMuteObserved { muted: true }, "MicMuteObserved { muted: true }"),
        (MicMuteObserved { muted: false }, "MicMuteObserved { muted: false }"),
    ];
    let mut count = 0;
    for length in 1..=5 {
        for mut encoded in 0..events.len().pow(length) {
            let mut sequence = [0; 5];
            let sequence = &mut sequence[..length as usize];
            for index in sequence.iter_mut().rev() {
                *index = encoded % events.len();
                encoded /= events.len();
            }
            let mut world = DeviceState::default();
            for (step, &index) in sequence.iter().enumerate() {
                apply(&mut world, 1, events[index].0);
                assert_eq!(
                    Device::check(&world),
                    Ok(()),
                    "generation 1 prefix {:?}",
                    sequence[..=step]
                        .iter()
                        .map(|&index| events[index].1)
                        .collect::<Vec<_>>()
                );
            }
            count += 1;
        }
    }
    assert_eq!(count, 111_110);
    writeln!(
        io::stdout().lock(),
        "{count} generation-1 sequences: Device::check = Ok(()) after each event"
    )
    .unwrap();
}
