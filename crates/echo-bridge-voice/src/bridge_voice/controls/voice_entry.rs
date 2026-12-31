//! Executable admission for configured calls with explicit local-fake routing.
use super::Configured;
use crate::bridge_settings::{
    SettingsHost,
    settings_process::{self, ProcessImage, ReplacementGate},
};
use crate::{Error, bridge_input::Settings};
use echo_link::LinkConnector;
use echo_media::{MediaPeer, Peer, PeerConfig, VideoUplink};
use std::cell::Cell;
use tokio::sync::oneshot;

/// Host clock and shutdown boundary. The binary uses real UTC and stdin EOF.
pub struct Control {
    pub utc_day: std::sync::Arc<dyn Fn() -> u64 + Send + Sync>,
    pub shutdown: oneshot::Receiver<bool>,
}

/// Build the threaded runtime used by the voice and operator entry points.
/// # Errors
/// Returns a fixed diagnostic if the runtime cannot start.
pub fn owner_runtime() -> Result<tokio::runtime::Runtime, Error> {
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder.worker_threads(2).enable_all();
    // Embedded Codex startup exceeds Tokio's default worker stack in debug builds.
    builder.thread_stack_size(8 * 1024 * 1024);
    builder.build().map_err(|_| Error::Unavailable)
}

/// Own runtime destruction and process replacement for the configured CLI.
/// The original active owner and accepted pending edits survive a failed exec.
///
/// # Errors
/// Returns fixed admission, runtime, control and cleanup failures.
pub fn execute_process(settings: Settings) -> Result<(), Error> {
    let image = ProcessImage::capture();
    let endpoint = settings.wyoming.clone();
    let media = media_config(settings.config.as_ref(), settings.model_url.is_some());
    let kill = settings
        .config
        .as_ref()
        .ok_or(Error::Input)?
        .audit
        .log_dir
        .join("bridge-kill");
    // Local fake routes stay on loopback; a real run measures its clock against the network.
    let local = settings.model_url.is_some();
    let mut configured = prepare(settings)?;
    if !local {
        configured = configured.with_default_time_servers();
    }
    let mut retained = None;
    loop {
        let completion = process_generation(&mut configured, endpoint.clone(), &media, retained, local)?;
        if !completion.restart_requested {
            return Ok(());
        }
        let mut host = completion.settings.ok_or(Error::Control)?;
        // process_generation has returned and destroyed its runtime: no socket,
        // device, child, lease or asynchronous control subscriber survives here.
        match settings_process::replacement_gate(Some(&kill))? {
            ReplacementGate::Shutdown => return Ok(()),
            ReplacementGate::Killed => (),
            ReplacementGate::Ready => {
                configured.replacement_attempt()?;
                match image.replace() {
                    Ok(never) => match never {},
                    Err(_) => configured.replacement_failed(&mut host)?,
                }
            }
        }
        retained = Some(host);
    }
}

fn process_generation(
    configured: &mut Configured,
    endpoint: echo_wyoming::Endpoint,
    media: &PeerConfig,
    retained: Option<Box<SettingsHost>>,
    local: bool,
) -> Result<super::RuntimeCompletion, Error> {
    let runtime = owner_runtime()?;
    runtime.block_on(async {
        let shutdown = settings_process::shutdown()?;
        let clean_stop = Cell::new(true);
        let cancelled = async { clean_stop.set(matches!(shutdown.await, Ok(true))) };
        let (connector, world) = crate::bridge_world::connector(endpoint, local)?;
        configured.set_world(Some(world.clone()));
        let result = configured
            .execute_generation(
                connector,
                async || {
                    Box::pin(Peer::create(media.clone()))
                        .await
                        .map_err(|_| Error::Unavailable)
                },
                vec![],
                cancelled,
                retained,
            )
            .await;
        let proof = world.publish();
        if clean_stop.get() {
            result.and_then(|completion| proof.map(|()| completion))
        } else {
            Err(Error::Control)
        }
    })
}

/// Runs the configured voice on `connector` until `control`'s shutdown: echo-bridge's simulated clock
/// drives it with its own World.
///
/// # Errors
/// Configuration admission, the runtime's own failure, or a shutdown that was not clean.
pub async fn execute<C: LinkConnector>(
    settings: Settings,
    control: Control,
    connector: C,
    world: Option<std::sync::Arc<crate::bridge_world::Controller>>,
) -> Result<(), Error> {
    let local = settings.model_url.is_some();
    let settings_witness = settings.sim_epoch.is_some();
    let media = media_config(settings.config.as_ref(), local);
    let mut configured = prepare(settings)?.with_clock(control.utc_day);
    configured.set_world(world);
    let clean_stop = Cell::new(true);
    let cancelled = async {
        clean_stop.set(matches!(control.shutdown.await, Ok(true)));
    };
    let peer = async || {
        Box::pin(Peer::create(media.clone()))
            .await
            .map_err(|_| Error::Unavailable)
    };
    // An explicit loopback epoch also drives the paired grant journey.
    // The controlled owner cannot replace the process, so refuse changes that require it.
    let result = if settings_witness {
        configured
            .without_settings_restart()
            .execute_with_settings(connector, peer, vec![], cancelled)
            .await
            .map(|_| ())
    } else {
        configured.execute(connector, peer, vec![], cancelled).await
    };
    if clean_stop.get() { result } else { Err(Error::Control) }
}

// Keep the single offline base/overlay read across executable admission. This
// prepares ownership without reopening the base or pending overlay.
pub(super) fn prepare(mut settings: Settings) -> Result<Configured, Error> {
    if (settings.sim_clock && settings.model_url.is_none()) || (settings.sim_epoch.is_some() && !settings.sim_clock) {
        return Err(Error::Input);
    }
    let config = settings.config.take().ok_or(Error::Input)?;
    if settings
        .startup
        .as_ref()
        .is_some_and(|startup| startup.config != config)
    {
        return Err(Error::Input);
    }
    let routes = settings
        .model_url
        .as_deref()
        .map(|model| crate::bridge_operator::LocalRoutes::configured(&settings.live_url, model, &config.codex))
        .transpose()?;
    let configured = Configured::admit(config, settings.trace, settings.health, settings.runner_skills)?;
    // A start-up restore from last-good shows on the screen unless a loader warning already does.
    let configured = match settings.startup.take() {
        Some(startup) => {
            let warning = startup.warning.as_ref().map(ToString::to_string);
            configured
                .with_effective(startup)
                .with_settings_warning(warning.or_else(crate::bridge_state::warning))
        }
        None => configured.with_settings_warning(settings.settings_warning.or_else(crate::bridge_state::warning)),
    };
    let configured = match routes {
        Some(routes) => configured.with_routes(routes).with_mcp_epoch(settings.sim_epoch),
        None => configured,
    };
    Ok(configured)
}

/// The peers of a configuration's calls: a `local` route stays on loopback, and
/// a call whose model takes the camera's video offers it from the start.
///
/// One answer serves every call of a process: a saved voice or camera setting
/// replaces the process, and until then calls keep the settings it started with.
fn media_config(config: Option<&echo_config::BridgeConfig>, local: bool) -> PeerConfig {
    let camera = config.is_some_and(|config| config.live.video_uplink(config.vision.stream));
    let mut media = PeerConfig {
        video: camera.then(VideoUplink::default),
        ..PeerConfig::default()
    };
    if local {
        media.interface_allowlist = vec![std::net::Ipv4Addr::LOCALHOST.into()];
        media.allow_loopback = true;
    }
    media
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_live_api_call_with_vision_on_offers_video() {
        const EXAMPLE: &str = include_str!("../../../../../examples/bridge.example.toml");
        for (protocol, stream, video) in [
            ("live_api", true, true),
            ("live_api", false, false),
            ("realtime", true, false),
            ("live", true, false),
        ] {
            let mode = format!("mode = \"api_key\"\nprotocol = \"{protocol}\"");
            let mut config =
                echo_config::BridgeConfig::from_toml_str(&EXAMPLE.replace("mode = \"chatgpt\"", &mode)).unwrap();
            config.vision.stream = stream;
            for local in [true, false] {
                let media = media_config(Some(&config), local);
                assert_eq!(media.video.is_some(), video, "{protocol} {stream}");
                assert_eq!(media.allow_loopback, local);
            }
        }
    }
}
