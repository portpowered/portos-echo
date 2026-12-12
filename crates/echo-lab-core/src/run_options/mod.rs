const ALLOWED: &[&str] = &[
    "--driver",
    "--bench",
    "--port",
    "--adb",
    "--stt",
    "--ring",
    "--out",
    "--python",
    "--keep-audio",
    "--speech-endpoint",
    "--speech-model",
    "--cancel-file",
    "--bridge",
    "--bridge-config",
    "--device-bridge",
    "--operator-confirm",
    "--wake-clip",
    // Accepted and ignored: the quiet-hours rule is removed (decisions.md, 2026-12-06).
    "--allow-quiet-hours",
    "--live",
];

mod bridge;
mod clip;
mod destination;
pub mod launcher;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub use bridge::{bundled_bridge, default_bridge, production_bridge, scenario_bridge};
pub use clip::{Clip, INVALID_CLIP};
pub use destination::destination;
pub use launcher::Launcher;

pub struct Options {
    pub wake_clip: Option<Clip>,
    pub sim: bool,
    pub bridge: Option<PathBuf>,
    pub bridge_config: Option<PathBuf>,
    /// The bridge runs on the Echo; this launcher says how to start, stop and read it.
    pub on_device: Option<Launcher>,
    pub scenarios: Vec<String>,
    pub port: PathBuf,
    pub adb: PathBuf,
    pub stt: PathBuf,
    pub python: String,
    pub ring: String,
    pub out: PathBuf,
    pub keep_audio: bool,
    pub speech: Option<(String, String)>,
    pub cancel: Option<PathBuf>,
    pub operator_confirm: Option<PathBuf>,
}

/// The fake-Live device lane is retired (A5): a nominated bridge configuration runs only with real Live.
const RETIRED: &str = "device: the fake-Live device lane is retired; use --live real with --bridge-config";

fn required<'a>(flags: &'a BTreeMap<String, String>, name: &str) -> Result<&'a str, String> {
    flags
        .get(name)
        .map(String::as_str)
        .ok_or_else(|| format!("run requires {name}"))
}

fn explicit(value: &str) -> Result<PathBuf, String> {
    let path = Path::new(value);
    if path.components().count() < 2 || !path.is_file() {
        return Err("run: --port and --adb require explicit executable paths".into());
    }
    path.canonicalize()
        .map_err(|_| "run: cannot resolve explicit executable".into())
}

fn collect(args: &[String]) -> Result<(Vec<String>, BTreeMap<String, String>), String> {
    let mut paths = Vec::new();
    let mut flags = BTreeMap::new();
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        if arg.starts_with("--") {
            let value = if arg == "--keep-audio" || arg == "--allow-quiet-hours" {
                "true".to_owned()
            } else {
                index += 1;
                args.get(index)
                    .filter(|s| !s.is_empty() && !s.starts_with("--"))
                    .ok_or("run: missing flag value")?
                    .clone()
            };
            if flags.insert(arg.clone(), value).is_some() {
                return Err("run: duplicate flag".into());
            }
        } else {
            paths.push(arg.clone());
        }
        index += 1;
    }
    Ok((paths, flags))
}

/// Parses `echo-lab run`'s arguments.
/// # Errors
/// An option is unknown, missing, duplicated, incoherent or names a missing file.
pub fn parse(args: &[String]) -> Result<Options, String> {
    let (scenarios, flags) = collect(args)?;
    if flags.keys().any(|key| !ALLOWED.contains(&key.as_str())) || scenarios.is_empty() {
        return Err("run: unknown option or missing scenario".into());
    }
    let real = live_selection(&flags)?;
    if flags.contains_key("--wake-clip") && required(&flags, "--driver")? == "sim" {
        return Err("run: --wake-clip is only supported with --driver device".into());
    }
    if required(&flags, "--driver")? == "sim" {
        return sim(scenarios, &flags);
    }
    if required(&flags, "--driver")? != "device" || required(&flags, "--bench")? != "ring" {
        return Err("run: only --driver device --bench ring is implemented".into());
    }
    required(&flags, "--stt")?;
    let speech = match (flags.get("--speech-endpoint"), flags.get("--speech-model")) {
        (None, None) => None,
        (Some(endpoint), Some(model)) => Some((endpoint.clone(), model.clone())),
        _ => return Err("run: text speech needs both --speech-endpoint and --speech-model".into()),
    };
    let ring = flags
        .get("--ring")
        .cloned()
        .or_else(|| std::env::var("ECHO_LAB_RING").ok())
        .filter(|s| !s.is_empty())
        .ok_or("run requires --ring or ECHO_LAB_RING")?;
    Ok(Options {
        sim: false,
        wake_clip: wake_clip(&flags)?,
        operator_confirm: flags.get("--operator-confirm").map(PathBuf::from),
        bridge: device_bridge(&flags)?,
        bridge_config: flags
            .get("--bridge-config")
            .map(String::as_str)
            .map(configuration_path)
            .transpose()?,
        on_device: Launcher::select(flags.get("--device-bridge"), flags.contains_key("--bridge"), real)?,
        scenarios,
        port: explicit(required(&flags, "--port")?)?,
        adb: explicit(required(&flags, "--adb")?)?,
        stt: PathBuf::from(required(&flags, "--stt")?),
        python: flags.get("--python").cloned().unwrap_or_else(|| "python".into()),
        ring,
        out: device_output(&flags),
        keep_audio: flags.contains_key("--keep-audio"),
        speech,
        cancel: flags.get("--cancel-file").map(PathBuf::from),
    })
}

#[allow(clippy::disallowed_methods, reason = "Existing host time")]
fn device_output(flags: &BTreeMap<String, String>) -> PathBuf {
    flags.get("--out").map_or_else(
        || {
            std::env::temp_dir().join(format!(
                "echo-lab-run-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ))
        },
        PathBuf::from,
    )
}

fn wake_clip(flags: &BTreeMap<String, String>) -> Result<Option<Clip>, String> {
    flags
        .get("--wake-clip")
        .map(|path| Clip::load(path, flags.get("--python").map_or("python", String::as_str)))
        .transpose()
}

#[allow(clippy::disallowed_methods, reason = "Existing host time")]
fn sim(scenarios: Vec<String>, flags: &BTreeMap<String, String>) -> Result<Options, String> {
    if scenarios.len() != 1
        || flags
            .keys()
            .any(|k| !["--driver", "--bridge", "--out", "--python", "--cancel-file"].contains(&k.as_str()))
    {
        return Err("sim: requires one scenario and sim options only".into());
    }
    let scenario = crate::lab_validate::load(&scenarios[0])?;
    let bridge = selected_bridge(flags, &scenario)?;
    let milestone = scenario["milestone"].as_str().ok_or("sim: missing milestone")?;
    if !milestone
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err("sim: milestone must be a portable directory name".into());
    }
    let base = std::env::temp_dir()
        .join("echo-lab-artifacts")
        .join("artifacts")
        .join(milestone);
    if !flags.contains_key("--out") {
        std::fs::create_dir_all(&base).map_err(|_| "sim: cannot create artifact parent")?;
    }
    let out = flags.get("--out").map_or_else(
        || {
            base.join(format!(
                "{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ))
        },
        PathBuf::from,
    );
    Ok(Options {
        sim: true,
        wake_clip: None,
        operator_confirm: None,
        bridge: Some(bridge),
        bridge_config: None,
        on_device: None,
        scenarios,
        port: PathBuf::new(),
        adb: PathBuf::new(),
        stt: PathBuf::new(),
        python: flags.get("--python").cloned().unwrap_or_else(|| "python3".into()),
        ring: String::new(),
        out,
        keep_audio: false,
        speech: None,
        cancel: flags.get("--cancel-file").map(PathBuf::from),
    })
}

fn device_bridge(flags: &BTreeMap<String, String>) -> Result<Option<PathBuf>, String> {
    match (flags.get("--bridge"), flags.get("--bridge-config")) {
        (None, None) => Ok(None),
        (None, Some(_)) if flags.contains_key("--device-bridge") => Ok(None),
        (Some(bridge), Some(_)) => explicit(bridge)
            .map(Some)
            .map_err(|_| "device: --bridge requires an explicit existing executable".into()),
        _ => Err("device: supply --bridge and --bridge-config together".into()),
    }
}

/// True for `--live real`. A device run with `--bridge-config` must name it.
fn live_selection(flags: &BTreeMap<String, String>) -> Result<bool, String> {
    let Some(value) = flags.get("--live") else {
        if flags.get("--driver").map(String::as_str) == Some("device") && flags.contains_key("--bridge-config") {
            return Err(RETIRED.into());
        }
        return Ok(false);
    };
    if value != "real" {
        return Err("device: --live accepts only real".into());
    }
    if flags.get("--driver").map(String::as_str) != Some("device")
        || flags.get("--bench").map(String::as_str) != Some("ring")
        || !(flags.contains_key("--bridge") || flags.contains_key("--device-bridge"))
        || !flags.contains_key("--bridge-config")
    {
        return Err("device: --live real requires device/ring with --bridge and --bridge-config".into());
    }
    Ok(true)
}

fn configuration_path(value: &str) -> Result<PathBuf, String> {
    let path = Path::new(value);
    if !path.is_file() {
        return Err("device: --bridge-config requires a readable TOML file".into());
    }
    Ok(path.to_owned())
}

fn selected_bridge(flags: &BTreeMap<String, String>, scenario: &serde_json::Value) -> Result<PathBuf, String> {
    Ok(if let Some(value) = flags.get("--bridge") {
        explicit(value)
            .map_err(|_| format!("sim: --bridge requires an explicit executable path to an existing file: {value}"))?
    } else {
        scenario_bridge(scenario)?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_selection_requires_explicit_real_and_configured_device_ring() {
        let flags = BTreeMap::from([
            ("--driver".into(), "device".into()),
            ("--bench".into(), "ring".into()),
            ("--bridge".into(), "nominated".into()),
            ("--bridge-config".into(), "nominated.toml".into()),
            ("--live".into(), "real".into()),
        ]);
        assert_eq!(live_selection(&flags), Ok(true));
        for name in ["--driver", "--bench", "--bridge", "--bridge-config"] {
            let mut missing = flags.clone();
            missing.remove(name);
            assert_eq!(
                live_selection(&missing),
                Err("device: --live real requires device/ring with --bridge and --bridge-config".into())
            );
        }
        for driver in ["sim", "cloud"] {
            let mut wrong = flags.clone();
            wrong.insert("--driver".into(), driver.into());
            assert!(live_selection(&wrong).is_err());
        }
        assert_eq!(live_selection(&BTreeMap::new()), Ok(false));
    }

    #[test]
    fn retired_fake_live_device_lane_is_refused_but_unconfigured_device_runs_remain() {
        let device = BTreeMap::from([("--driver".into(), "device".into()), ("--bench".into(), "ring".into())]);
        assert_eq!(live_selection(&device), Ok(false));
        let mut configured = device.clone();
        configured.insert("--bridge-config".into(), "nominated.toml".into());
        assert_eq!(live_selection(&configured), Err(RETIRED.into()));
        configured.insert("--bridge".into(), "nominated".into());
        assert_eq!(live_selection(&configured), Err(RETIRED.into()));
        assert_eq!(
            RETIRED,
            "device: the fake-Live device lane is retired; use --live real with --bridge-config"
        );
    }

    #[test]
    fn device_bridge_pair_is_required_before_tool_paths() {
        let base = [
            "scenario.yaml",
            "--driver",
            "device",
            "--bench",
            "ring",
            "--stt",
            "unused",
            "--ring",
            "fixture",
        ];
        for (option, error) in [
            ("--bridge", "device: supply --bridge and --bridge-config together"),
            ("--bridge-config", RETIRED),
        ] {
            let mut args: Vec<String> = base.iter().map(|s| (*s).into()).collect();
            args.extend([option.into(), "./missing".into()]);
            assert_eq!(parse(&args).err().unwrap(), error);
        }
    }
}
