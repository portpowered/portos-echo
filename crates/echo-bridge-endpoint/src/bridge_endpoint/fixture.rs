//! Fixtures for the endpoint's T3 tests, here and in echo-bridge: a runtime on a
//! loopback gateway and a per-test TLS bundle. They return `Option`/`Result` and never panic.
use super::{
    Control, Runtime,
    snapshot::{self, CameraSource},
    transport::Transport,
};
use echo_mcp_auth::EndpointExchange;
use std::{io, path::Path, path::PathBuf, process::Command, sync::Arc};

impl Runtime {
    /// The endpoint runtime against a loopback gateway (`gateway` is its URL template)
    /// and the API at `api_base`, answered by `exchange`; none if the gateway refuses
    /// the template. `camera` answers the snapshot commands within the quick
    /// window, as on athena, so the T3 timings count from 3 s; each board's
    /// window is a T1 case (`bridge_camera::check_tests`).
    #[must_use]
    pub fn loopback(
        home: PathBuf,
        api_base: &str,
        exchange: EndpointExchange,
        gateway: &str,
        camera: Option<Arc<dyn CameraSource>>,
        initial: &echo_config::PortosEndpoint,
    ) -> Option<(Self, Control)> {
        let mut transport = Transport::new(gateway, api_base, true, None)?;
        transport.camera.source = camera;
        transport.camera.window = snapshot::Board::of("athena").capture_window;
        Some(Self::new(home, api_base.into(), exchange, transport, initial))
    }
}

/// Write a self-signed P-256 server certificate for `127.0.0.1` (or, with
/// `wrong_hostname`, for an unrelated name) to `root/ca.pem` and its key to
/// `root/key.pem`, with the `openssl` command.
///
/// # Errors
/// The command could not run, or failed with its standard error as the message.
pub fn certificate(root: &Path, wrong_hostname: bool) -> io::Result<()> {
    let san = if wrong_hostname {
        "DNS:unrelated.invalid"
    } else {
        "IP:127.0.0.1"
    };
    let made = Command::new("openssl")
        .current_dir(root)
        .args([
            "req",
            "-x509",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:P-256",
            "-nodes",
            "-days",
            "1",
            "-subj",
            "/CN=synthetic",
            "-addext",
            &format!("subjectAltName={san}"),
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-addext",
            "extendedKeyUsage=serverAuth",
            "-keyout",
            "key.pem",
            "-out",
            "ca.pem",
        ])
        .output()?;
    if made.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(String::from_utf8_lossy(&made.stderr).into_owned()))
    }
}
