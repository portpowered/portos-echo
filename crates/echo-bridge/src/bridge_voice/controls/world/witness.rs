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
pub(super) fn report(state: &State) -> Report {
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
    let violation = state
        .first_violation
        .as_ref()
        .map(render)
        .or_else(|| state.world.check().as_ref().err().map(render));
    Report::new(snapshot, violation, state.world.pacer.playback.quiescent())
}

// The fixed-diagnostic and malformed-report cases live with the shape in echo-contracts.
#[cfg(test)]
#[test]
fn pacer_world_report_accepts_only_fixed_diagnostics() {
    let controller = Controller::new();
    assert_eq!(report(&controller.state()).verdict().unwrap(), None);
    let mut state = controller.state();
    state.world.step(
        &mut echo_core_api::Event::Pacer(echo_core_api::PacerEvent::RunOpened {
            lead_ms: 200,
            adaptive: false,
        }),
        &mut echo_core_api::Commands::default(),
    );
    assert_eq!(report(&state).verdict().unwrap(), Some(PACER_QUIESCENT));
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
    assert_eq!(report(&state).verdict().unwrap(), None);

    // Exercise the private report with the session violation captured at step
    // time, followed by a separate failure in the final World snapshot.
    state.first_violation = Some(Broken {
        field: "session.idle_deadline",
        expected: "absent without active run",
        actual: "present",
    });
    state.world.step(
        &mut Event::Pacer(PacerEvent::RunOpened {
            lead_ms: 200,
            adaptive: false,
        }),
        &mut Commands::default(),
    );
    controller.check_step(&mut state);
    let encoded = serde_json::to_vec(&report(&state)).unwrap();
    let decoded: Report = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(decoded.verdict().unwrap(), Some(SESSION_IDLE_DEADLINE));
}

fn render(broken: &Broken) -> String {
    format!(
        "{}: expected {}, actual {}",
        broken.field, broken.expected, broken.actual
    )
}
