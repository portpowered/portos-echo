//! Private World result used by the loopback scenario harness and its W1 child.
use super::{Controller, State};
use crate::Error;
pub use echo_contracts::world_witness::{DIRECTORY_ENV, REPORT_FILE, Report, SEED_ENV, TRACE_TICK_ENV};
use echo_contracts::world_witness::{Device, Flag, Snapshot, Trace};
use echo_core_api::{Broken, LinkState};
use rustix::fs::{self, Dir, Mode, OFlags};
use std::{fs::File, net::SocketAddr, os::fd::OwnedFd, path::Path, sync::Arc};

#[cfg(test)]
const PACER_QUIESCENT: &str = "pacer.quiescent: expected true, actual false";
#[cfg(test)]
const SESSION_IDLE_DEADLINE: &str = "session.idle_deadline: expected absent without active run, actual present";

pub(super) struct Witness {
    directory: OwnedFd,
    pub(super) seed: Option<u64>,
}

impl Witness {
    pub(super) fn open(local: bool) -> Result<Option<Self>, Error> {
        let Some(path) = std::env::var_os(DIRECTORY_ENV).filter(|_| local) else {
            return Ok(None);
        };
        let path = Path::new(&path);
        if !path.is_absolute() {
            return Err(Error::Input);
        }
        let directory = fs::open(
            path,
            OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| Error::Input)?;
        let metadata = fs::fstat(&directory).map_err(|_| Error::Input)?;
        if metadata.st_mode & 0o777 != 0o700 || metadata.st_uid != rustix::process::geteuid().as_raw() {
            return Err(Error::Input);
        }
        for entry in Dir::read_from(&directory).map_err(|_| Error::Input)? {
            if !matches!(entry.map_err(|_| Error::Input)?.file_name(), name if name == c"." || name == c"..") {
                return Err(Error::Input);
            }
        }
        let seed = std::env::var_os(SEED_ENV)
            .map(|seed| seed.to_str().and_then(|seed| seed.parse().ok()).ok_or(Error::Input))
            .transpose()?;
        Ok(Some(Self { directory, seed }))
    }

    pub(super) fn publish(&self, report: &Report) -> Result<(), Error> {
        let temporary = ".world-check.tmp";
        let fd = fs::openat(
            &self.directory,
            temporary,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(|_| Error::Control)?;
        let result = serde_json::to_writer(File::from(fd), report).map_err(|_| Error::Control);
        let result = result.and_then(|()| {
            fs::linkat(
                &self.directory,
                temporary,
                &self.directory,
                REPORT_FILE,
                fs::AtFlags::empty(),
            )
            .map_err(|_| Error::Control)
        });
        let cleanup = fs::unlinkat(&self.directory, temporary, fs::AtFlags::empty()).map_err(|_| Error::Control);
        result.and(cleanup)
    }
}

/// W1 uses the same controller with the raw Wyoming client and its own trace format.
pub struct HelperWorld {
    controller: Arc<Controller>,
    address: SocketAddr,
}

impl HelperWorld {
    /// # Errors
    /// Rejects an invalid private witness directory for the local helper.
    pub fn new(address: SocketAddr) -> Result<Self, Error> {
        if !address.ip().is_loopback() || address.port() == 0 {
            return Err(Error::Input);
        }
        Ok(Self {
            controller: Controller::with_witness(Witness::open(true)?),
            address,
        })
    }

    /// # Errors
    /// Reports transport admission errors from the Wyoming client.
    pub async fn connect(&self) -> Result<echo_wyoming::WyomingClient, echo_wyoming::Error> {
        echo_wyoming::WyomingClient::connect_endpoint(
            self.address.into(),
            echo_wyoming::ClientOptions::default(),
            self.controller.clone(),
        )
        .await
    }

    pub fn trace_failed(&self) {
        self.controller.trace_failed();
    }

    /// # Errors
    /// Reports failure to atomically publish the final private result.
    pub fn publish(&self) -> Result<(), Error> {
        self.controller.close_trace();
        self.controller.publish()
    }
}

/// Builds the private result from the session World; the shape lives in echo-contracts.
pub(super) fn report(state: &State, first_violation: Option<&Broken>) -> Report {
    let device = state.world.device.current();
    let snapshot = Snapshot {
        device: Device {
            connected: Flag(device.link != LinkState::Disconnected),
            registered: Flag(device.link == LinkState::Registered),
            run_open: Flag(device.run_open),
            capture_open: Flag(device.capture_open),
            mic_muted: device.privacy.mic_muted,
            mute_latched: device.privacy.mute_latched,
            speaker_volume: device.speaker_volume,
            speaker_muted: device.speaker_muted,
        },
        trace: Trace {
            pending_rows: state.world.trace.pending_rows(),
            writer_failed: state.world.trace.writer_failed(),
        },
    };
    let violation = first_violation
        .map(render)
        .or_else(|| state.world.check().as_ref().err().map(render));
    Report::new(snapshot, violation, state.world.pacer.playback.quiescent())
}

fn render(broken: &Broken) -> String {
    format!(
        "{}: expected {}, actual {}",
        broken.field, broken.expected, broken.actual
    )
}

// The fixed-diagnostic and malformed-report cases live with the shape in echo-contracts.
#[cfg(test)]
#[test]
fn pacer_world_report_accepts_only_fixed_diagnostics() {
    let controller = Controller::new();
    assert_eq!(report(&controller.state(), None).verdict().unwrap(), None);
    let mut state = controller.state();
    state.world.step(
        &mut echo_core_api::Event::Pacer(echo_core_api::PacerEvent::RunOpened {
            lead_ms: 200,
            adaptive: false,
        }),
        &mut echo_core_api::Commands::default(),
    );
    assert_eq!(report(&state, None).verdict().unwrap(), Some(PACER_QUIESCENT));
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn session_world_preserves_the_first_safe_failure_through_report_decoding() {
    use echo_core_api::{Commands, Event, PacerEvent};
    let directory = tempfile::tempdir().unwrap();
    let witness = Witness {
        directory: File::open(directory.path()).unwrap().into(),
        seed: Some(101),
    };
    let controller = Controller::with_witness(Some(witness));
    let mut state = controller.state();
    assert_eq!(report(&state, None).verdict().unwrap(), None);

    // Exercise the private report with the session violation captured at step
    // time, followed by a separate failure in the final World snapshot.
    controller
        .first_violation
        .set(Broken {
            field: "session.idle_deadline",
            expected: "absent without active run",
            actual: "present",
        })
        .unwrap();
    state.world.step(
        &mut Event::Pacer(PacerEvent::RunOpened {
            lead_ms: 200,
            adaptive: false,
        }),
        &mut Commands::default(),
    );
    controller.check_step(&mut state);
    let encoded = serde_json::to_vec(&report(&state, controller.violation().as_ref())).unwrap();
    let decoded: Report = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(decoded.verdict().unwrap(), Some(SESSION_IDLE_DEADLINE));
}

#[cfg(test)]
mod tests {
    use super::*;
    use echo_core_api::{DeviceControl, DeviceEvent};
    use std::io::{self, Write};

    const SPEAKER_VOLUME: Broken = Broken {
        field: "device.speaker_volume",
        expected: "0..=100",
        actual: "out of range",
    };

    fn observe_volume(controller: &Controller, generation: u64, volume: u8) {
        let view = controller.observe(
            generation,
            DeviceEvent::SpeakerObserved {
                volume: Some(volume),
                muted: Some(false),
            },
        );
        assert_eq!(view.speaker_volume, Some(volume));
    }

    #[tokio::test(start_paused = true)]
    async fn world_step_violation_valid_fixture_drops_cleanly() {
        let fixture = Controller::for_voice_fixture();
        let (generation, _) = fixture.connect();
        observe_volume(&fixture, generation, 100);
        assert_eq!(fixture.violation(), None);
        drop(fixture);
        writeln!(io::stdout().lock(), "speaker=100 violation=None fixture_drop=ok").unwrap();
    }

    #[cfg(debug_assertions)]
    #[tokio::test(start_paused = true)]
    #[should_panic(expected = "voice fixture recorded a World violation")]
    async fn world_step_violation_transient_failure_rejects_fixture_at_drop() {
        let fixture = Controller::for_voice_fixture();
        let (generation, _) = fixture.connect();
        observe_volume(&fixture, generation, 101);
        assert_eq!(fixture.violation(), Some(SPEAKER_VOLUME));
        observe_volume(&fixture, generation, 100);
        assert_eq!(fixture.state().world.check(), Ok(()));
        assert_eq!(fixture.violation(), Some(SPEAKER_VOLUME));
        writeln!(
            io::stdout().lock(),
            "speaker=101 -> 100 first_violation={:?}",
            fixture.violation()
        )
        .unwrap();
        drop(fixture);
    }

    #[tokio::test(start_paused = true)]
    async fn world_step_violation_eligibility_and_attached_report() {
        let policy = [(false, false), (false, true), (true, false), (true, true)]
            .map(|(debug, witness)| super::super::checks_enabled(debug, witness));
        assert_eq!(policy, [false, true, true, true]);
        let directory = tempfile::tempdir().unwrap();
        let witness = Witness {
            directory: File::open(directory.path()).unwrap().into(),
            seed: Some(101),
        };
        let controller = Controller::with_witness(Some(witness));
        let (generation, _) = controller.connect();
        observe_volume(&controller, generation, 101);
        observe_volume(&controller, generation, 100);
        assert_eq!(controller.violation(), Some(SPEAKER_VOLUME));
        controller.publish().unwrap();
        let published: Report =
            serde_json::from_reader(File::open(directory.path().join(REPORT_FILE)).unwrap()).unwrap();
        let verdict = published.verdict().unwrap();
        assert_eq!(
            verdict,
            Some("device.speaker_volume: expected 0..=100, actual out of range")
        );
        writeln!(
            io::stdout().lock(),
            "checks_enabled={policy:?} witness_verdict={verdict:?}"
        )
        .unwrap();

        let unattached = Controller::new();
        let (generation, _) = unattached.connect();
        observe_volume(&unattached, generation, 101);
        observe_volume(&unattached, generation, 100);
        assert_eq!(unattached.violation(), cfg!(debug_assertions).then_some(SPEAKER_VOLUME));
    }
}
