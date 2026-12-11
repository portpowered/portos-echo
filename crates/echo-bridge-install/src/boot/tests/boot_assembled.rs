//! T3 boot journey through both controller modes over one synthetic installation.
//!
//! The firewall writer and the supervisor run on their own threads but in lockstep on one
//! virtual clock: each rendezvous hands the shared installation to the other side, so only one
//! of them runs fixture commands at a time. Neither side waits on wall time. A side that stops
//! early drops its channel ends, which fails the other side's next handoff at once.

use std::{fs, sync::mpsc::sync_channel, thread};

use echo_boot::{Role, Slot};

use super::{
    boot_device_services,
    fake::Fake,
    filter_fixture::{FilterFixture, STOCK},
    fixture_result,
};
use crate::boot::{Mode, execute};

const END: u64 = 270_000;
/// The writer's watch ticks, each a handoff with the supervisor. It repairs the flush at 5 s and
/// confirms at 10 s, then sleeps through the fallback cycles, where nothing touches the firewall,
/// and watches again across the park and the resume.
const WRITER_TICKS: [u64; 6] = [5000, 10_000, 255_000, 260_000, 265_000, END];

#[test]
fn boot_assembled_repairs_flush_and_falls_back_then_parks_and_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("selection.json");
    let (mut filter, device) = boot_device_services::fixture(root);
    fs::create_dir(root.join("installed")).unwrap();
    filter.write("installed/base.apk", "fixture-apk:old");
    filter.write("bin/echo-screen.apk", "fixture-apk:new");
    filter.events.push((4999, |fixture| fixture.write("iptables", STOCK)));

    thread::scope(|scope| {
        let (advance, tick) = sync_channel::<u64>(0);
        let (waiting, next) = sync_channel::<u64>(0);
        let watcher_path = &path;
        let writer = scope.spawn(move || {
            let mut writer = Fake::new(watcher_path, END);
            writer.firewall = Some(FilterFixture::attach(root));
            writer.jump = Some((WRITER_TICKS[1], WRITER_TICKS[2]));
            writer.synchronize = Some(Box::new(move |time| {
                waiting
                    .send(time)
                    .expect("supervisor ended before taking the writer's tick");
                let released = tick.recv().expect("supervisor ended before releasing the writer");
                assert_eq!(released, time);
            }));
            execute(Mode::Firewall, &mut writer).unwrap();
            assert_eq!(writer.logs, ["firewall ready"]);
        });
        let first = next.recv().expect("writer ended before its first tick");
        assert_eq!(first, WRITER_TICKS[0]);
        filter.write("time", "0");
        let mut runner = Fake::new(&path, END);
        runner.ready_current = false;
        runner.parked = Some((255_000, 260_000));
        runner.samples = vec![4999, 5000];
        // One sample through the getprop fixture stands for the 1 Hz Wi-Fi sampling, whose
        // resolvers never change in this journey.
        runner.steady_network = Some(device.commands.network(&device.runtime).unwrap());
        runner.services = Some(device);
        runner.firewall = Some(filter);
        let transcript = FilterFixture::attach(root);
        runner.synchronize = Some(Box::new(move |time| {
            let Some(at) = WRITER_TICKS.iter().position(|&tick| tick == time) else {
                return;
            };
            advance
                .send(time)
                .expect("writer ended before taking the supervisor's tick");
            if let Some(&following) = WRITER_TICKS.get(at + 1) {
                let waiting = next.recv().expect("writer ended before its next tick");
                assert_eq!(waiting, following);
                transcript.write("time", &time.to_string());
            }
        }));
        execute(Mode::Run, &mut runner).unwrap();
        writer.join().unwrap();
        assert_journey(&mut runner);
    });
}

fn assert_journey(runner: &mut Fake<'_>) {
    assert_eq!(runner.times(Role::Core), [0, 63_000, 126_000, 189_000, 260_000]);
    assert_eq!(runner.times(Role::Device), [0, 189_000, 260_000]);
    assert_eq!(runner.acks, [(0, false), (255_000, true), (260_000, false)]);
    assert_eq!(
        runner.tries,
        [(0, 0), (60_000, 1), (123_000, 2), (186_000, 3), (249_000, 0)]
    );
    assert_eq!(runner.journal().slot(), Slot::Previous);
    assert!(
        runner
            .starts
            .iter()
            .filter(|start| start.0 >= 189_000)
            .all(|start| start.2 == Slot::Previous)
    );
    let filter = fixture_result(runner.firewall.as_ref().ok_or("missing assembled firewall fixture"));
    assert_eq!(
        filter.restores(),
        [
            "0 iptables-restore -w --noflush",
            "0 ip6tables-restore -w --noflush",
            "5000 iptables-restore -w --noflush",
        ]
    );
    assert_eq!(filter.read("installed/base.apk"), "fixture-apk:new");
    assert_eq!(
        filter
            .read("device-commands")
            .lines()
            .filter(|line| line.contains("pm install -r"))
            .count(),
        1
    );
}
