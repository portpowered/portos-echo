//! A detached owner finishes allocation and cleanup even when its caller cancels.
use super::{Health, ScreenEvents};
use crate::{Failure, Result, adb::Adb, cli::Options};
use echo_contracts::secret::Secret;
use std::ffi::OsString;
use tokio::{sync::oneshot, task::JoinHandle, time::Instant};

/// Dynamically allocated forwards to the screen and health servers. No remove-all,
/// fixed local port, device serial or pairing credential is exposed by it.
pub struct ForwardSession {
    screen: u16,
    health: u16,
    lease: Lease,
}

/// This invocation's forwards, removed when it is closed or dropped.
struct Lease {
    release: Option<oneshot::Sender<()>>,
    owner: JoinHandle<Result<()>>,
}

/// One forward to allocate. Local port 0 lets adb choose.
#[derive(Clone, Copy)]
struct Mapping {
    local: u16,
    remote: u16,
}

/// The same port on this PC and on the Echo, for a sign-in that returns to this
/// PC's own loopback address (GPT-Live 1.2 design, section 6.3).
pub(crate) struct CallbackForward(Lease);

impl CallbackForward {
    /// # Errors
    /// `connection_port_in_use` when anything on this PC holds the port, or the
    /// fixed forward, cleanup and deadline categories.
    pub(super) async fn open(adb: Adb, port: u16, deadline: Instant) -> Result<Self> {
        // The sign-in returns to exactly this port, so no other will do.
        std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
            .map_err(|_| Failure("connection_port_in_use"))?;
        let mapping = Mapping {
            local: port,
            remote: port,
        };
        let (lease, _) = Lease::take(adb, vec![mapping], deadline).await?;
        Ok(Self(lease))
    }

    /// # Errors
    /// Fixed cleanup failure, never adb bytes or identifiers.
    pub(crate) async fn close(self) -> Result<()> {
        self.0.close().await
    }
}

impl ForwardSession {
    /// Remote ports come from the installed configuration, never a host address.
    /// # Errors
    /// Fixed device, allocation or deadline categories.
    pub async fn open(options: &Options, remote: [u16; 2], deadline: Instant) -> Result<Self> {
        if remote.contains(&0) {
            return Err(Failure("setup_forward_failed"));
        }
        if Instant::now() >= deadline {
            return Err(Failure("setup_timeout"));
        }
        let mut adb = Adb::discover(options.adb.as_deref())?;
        tokio::time::timeout_at(deadline, adb.select(options.serial.as_deref()))
            .await
            .map_err(|_| Failure("setup_timeout"))??;
        Self::selected(adb, remote, deadline).await
    }

    pub(super) async fn selected(adb: Adb, remote: [u16; 2], deadline: Instant) -> Result<Self> {
        if remote.contains(&0) {
            return Err(Failure("setup_forward_failed"));
        }
        let mappings = remote.map(|remote| Mapping { local: 0, remote });
        let (lease, ports) = Lease::take(adb, mappings.to_vec(), deadline).await?;
        Ok(Self {
            screen: ports[0],
            health: ports[1],
            lease,
        })
    }

    /// This host's end of the forward to the screen server.
    pub(crate) fn screen_port(&self) -> u16 {
        self.screen
    }

    /// # Errors
    /// The existing bounded HTTP observer's fixed categories.
    pub async fn health(&self, deadline: Instant) -> Result<Health> {
        super::health(self.health, deadline).await
    }

    /// # Errors
    /// The existing authenticated SSE observer's fixed categories.
    pub async fn screen(&self, pairing: &Secret<String>, deadline: Instant) -> Result<ScreenEvents> {
        ScreenEvents::connect(self.screen, pairing, deadline).await
    }

    /// Observe existing grant status on this lease's authenticated screen port.
    /// # Errors
    /// Fixed settings, pairing, HTTP or deadline categories.
    pub async fn link_required(&self, pairing: &Secret<String>, deadline: Instant) -> Result<bool> {
        super::link_required(self.screen, pairing, deadline).await
    }

    /// Wait for cleanup before reporting an operation's result. Dropping this
    /// session also releases the lease, with cleanup continuing on the runtime.
    /// # Errors
    /// Fixed cleanup failure, never adb bytes or identifiers.
    pub async fn close(self) -> Result<()> {
        self.lease.close().await
    }
}

impl Lease {
    async fn take(adb: Adb, mappings: Vec<Mapping>, deadline: Instant) -> Result<(Self, Vec<u16>)> {
        if Instant::now() >= deadline {
            return Err(Failure("setup_timeout"));
        }
        let (ready, response) = oneshot::channel();
        let (release, released) = oneshot::channel();
        let owner = tokio::spawn(own(adb, mappings, ready, released, deadline));
        let outcome = tokio::time::timeout_at(deadline, response)
            .await
            .map_err(|_| Failure("setup_timeout"))
            .and_then(|result| result.map_err(|_| Failure("setup_forward_failed")))
            .and_then(std::convert::identity);
        let ports = match outcome {
            Ok(ports) => ports,
            Err(error) => {
                // Stop requesting work, then drain its bounded cleanup before
                // a failure can reach a command's terminal result/runtime exit.
                drop(release);
                owner.await.map_err(|_| Failure("setup_forward_cleanup_failed"))??;
                return Err(error);
            }
        };
        let release = Some(release);
        Ok((Self { release, owner }, ports))
    }

    async fn close(mut self) -> Result<()> {
        self.release.take();
        self.owner.await.map_err(|_| Failure("setup_forward_cleanup_failed"))?
    }
}

async fn own(
    adb: Adb,
    mappings: Vec<Mapping>,
    ready: oneshot::Sender<Result<Vec<u16>>>,
    released: oneshot::Receiver<()>,
    deadline: Instant,
) -> Result<()> {
    let mut allocated = Vec::new();
    let result = allocate(&adb, &mappings, &mut allocated, &ready, deadline).await;
    let wait = result.is_ok();
    if ready.send(result).is_ok() && wait {
        let _ = released.await;
    }
    let mut clean = true;
    for Mapping { local, remote } in allocated.into_iter().rev() {
        // Removal is scoped to the selected device and this allocation only.
        clean &= adb.remove_forward(local, remote).await.is_ok();
    }
    if !clean {
        return Err(Failure("setup_forward_cleanup_failed"));
    }
    Ok(())
}

async fn allocate(
    adb: &Adb,
    mappings: &[Mapping],
    allocated: &mut Vec<Mapping>,
    ready: &oneshot::Sender<Result<Vec<u16>>>,
    deadline: Instant,
) -> Result<Vec<u16>> {
    for &mapping in mappings {
        if ready.is_closed() || Instant::now() >= deadline {
            return Err(Failure("setup_timeout"));
        }
        if mapping.local != 0 {
            // Known before adb answers, so an unclear answer is cleaned up too.
            allocated.push(mapping);
        }
        let raw = adb
            .forward(&[
                OsString::from("--no-rebind"),
                OsString::from(format!("tcp:{}", mapping.local)),
                OsString::from(format!("tcp:{}", mapping.remote)),
            ])
            .await?;
        // Older adb versions print nothing for a port they were given.
        if mapping.local != 0 {
            if !raw.trim().is_empty() && parse_port(&raw) != Ok(mapping.local) {
                return Err(Failure("setup_forward_failed"));
            }
            continue;
        }
        let local = parse_port(&raw)?;
        if allocated.iter().any(|taken| taken.local == local) {
            return Err(Failure("setup_forward_failed"));
        }
        allocated.push(Mapping { local, ..mapping });
    }
    Ok(allocated.iter().map(|mapping| mapping.local).collect())
}

fn parse_port(raw: &str) -> Result<u16> {
    let number = raw.strip_suffix('\n').unwrap_or(raw);
    if number.is_empty() || number.starts_with('0') || !number.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Failure("setup_forward_failed"));
    }
    number
        .parse()
        .ok()
        .filter(|port| *port != 0)
        .ok_or(Failure("setup_forward_failed"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocated_port_is_one_canonical_nonzero_number() {
        assert_eq!(parse_port("12345\n"), Ok(12345));
        assert_eq!(parse_port("65535"), Ok(65535));
        for raw in [
            "",
            "0",
            "01",
            "65536",
            "-1",
            " 123",
            "123\n\n",
            "123\nSYNTHETIC-TOKEN",
            "123\r\n",
        ] {
            assert_eq!(parse_port(raw), Err(Failure("setup_forward_failed")));
        }
    }
}
