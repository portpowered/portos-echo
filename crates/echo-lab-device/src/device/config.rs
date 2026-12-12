use std::{io::Write, path::Path};

use super::super::{run_command, run_options::Options};
mod real;
pub mod scenario;
pub(crate) mod setup;
pub(crate) mod voice;

/// The bridge configuration a device run uses: the operator's file, derived for the scenario.
///
/// # Errors
/// Returns the failure as text, such as an unreadable or invalid configuration.
#[allow(clippy::disallowed_methods, reason = "Existing host time")]
pub fn load(options: &Options) -> Result<Option<String>, String> {
    let Some(path) = &options.bridge_config else {
        return Ok(None);
    };
    let contents =
        std::fs::read_to_string(path).map_err(|_| "device: invalid or unsafe nominated bridge configuration")?;
    let config = echo_config::BridgeConfig::from_toml_str(&contents).map_err(|error| {
        if error.to_string().contains("secrets go in files, not config") {
            "device: inline secret in bridge configuration"
        } else {
            "device: invalid or unsafe nominated bridge configuration"
        }
    })?;
    if config.echo.host != "127.0.0.1" {
        return Err("device: echo.host must be 127.0.0.1; forward the Echo's Wyoming port with adb forward".into());
    }
    if setup::requested(options)? {
        setup::port(&config)?;
    }
    let settings = voice::collect(options)?;
    // Every configured device run is real Live (A5): pass the nomination through, or overlay only voice.
    real::separate(&config, path, &options.out)?;
    if settings.is_empty() {
        return Ok(Some(contents));
    }
    let bytes = run_command::controlled(
        Path::new(&options.python),
        &[
            "-c".into(),
            include_str!("config.py").into(),
            path.to_string_lossy().into_owned(),
            serde_json::to_string(&settings).map_err(|_| "device: cannot encode voice settings")?,
            "real".into(),
        ],
        std::time::Instant::now() + std::time::Duration::from_secs(5),
        options.cancel.as_deref(),
    )
    .map_err(|_| "device: invalid or unsafe nominated bridge configuration")?;
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| "device: invalid configuration result")?;
    let derived = value["toml"].as_str().ok_or("device: missing configuration result")?;
    echo_config::BridgeConfig::from_toml_str(derived)
        .map_err(|error| format!("device: invalid projected configuration: {error}"))?;
    voice::validate(&contents, derived, &settings)?;
    Ok(Some(derived.to_owned()))
}

pub(super) fn write_private(path: &Path, contents: &str) -> Result<(), String> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .and_then(|mut file| file.write_all(contents.as_bytes()))
        .map_err(|_| "device: cannot write private configuration".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const REFUSAL: &str = "device: invalid or unsafe nominated bridge configuration";

    fn nomination() -> String {
        include_str!("../../../../examples/bridge.example.toml")
            .lines()
            .map(|line| {
                if line.starts_with("host =") {
                    "host = \"127.0.0.1\""
                } else if line.starts_with("listen =") {
                    "listen = \"127.0.0.1:0\""
                } else {
                    line
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    // T3: real Python/filesystem, synthetic inputs only. The audit hook observes
    // opens and directory access independently of the sentinel equality check.
    #[allow(clippy::disallowed_methods, reason = "Host time for test")]
    fn observed_config(path: &Path, home: &Path, settings: &str, mode: &str) -> serde_json::Value {
        let observer = r"
import contextlib, io, json, os, sys
code, config, home, settings, mode = sys.argv[1:]
home = os.path.normcase(os.path.abspath(home))
accesses = []
def observe(event, args):
    if event not in ('open', 'os.listdir', 'os.scandir', 'os.chdir'):
        return
    if args and isinstance(args[0], (str, bytes, os.PathLike)):
        path = os.path.normcase(os.path.abspath(os.fsdecode(args[0])))
        if path == home or path.startswith(home + os.sep):
            accesses.append(event)
sys.addaudithook(observe)
sys.argv = ['config.py', config, settings, mode]
stdout, stderr = io.StringIO(), io.StringIO()
status = 0
with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
    try:
        exec(compile(code, 'config.py', 'exec'), {'__name__': '__main__'})
    except SystemExit as error:
        status = error.code
print(json.dumps(dict(status=status, stdout=stdout.getvalue(),
                      stderr=stderr.getvalue(), accesses=accesses)))
";
        let bytes = run_command::controlled(
            Path::new("python3"),
            &[
                "-c".into(),
                observer.into(),
                include_str!("config.py").into(),
                path.to_string_lossy().into_owned(),
                home.to_string_lossy().into_owned(),
                settings.into(),
                mode.into(),
            ],
            std::time::Instant::now() + std::time::Duration::from_secs(5),
            None,
        )
        .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[test]
    fn t3_device_config_projection_without_real_live_is_refused_before_any_access() {
        let root = tempfile::tempdir().unwrap();
        let protected = root.path().join("protected");
        std::fs::create_dir(&protected).unwrap();
        let sentinel = b"inert synthetic sentinel\n";
        std::fs::write(protected.join("auth.json"), sentinel).unwrap();
        let path = root.path().join("nomination.toml");
        let home = serde_json::to_string(&protected.to_string_lossy()).unwrap();
        for contents in [nomination(), format!("{}\n[codex]\nhome = {home}\n", nomination())] {
            echo_config::BridgeConfig::from_toml_str(&contents).unwrap();
            std::fs::write(&path, &contents).unwrap();
            for mode in ["fake", "projection"] {
                let observed = observed_config(&path, root.path(), "{}", mode);
                assert_eq!(observed["status"], 1, "mode={mode}");
                assert_eq!(observed["stdout"], "");
                assert_eq!(observed["stderr"], format!("{REFUSAL}\n"));
                // Refused before the nomination or anything it names is opened.
                assert_eq!(observed["accesses"], serde_json::json!([]));
            }
            assert_eq!(std::fs::read_to_string(&path).unwrap(), contents);
        }
        assert_eq!(std::fs::read(protected.join("auth.json")).unwrap(), sentinel);
        assert_eq!(std::fs::read_dir(protected).unwrap().count(), 1);
    }

    #[test]
    fn t3_device_config_real_overlay_never_opens_protected_state() {
        let root = tempfile::tempdir().unwrap();
        let protected = root.path().join("protected");
        std::fs::create_dir(&protected).unwrap();
        let sentinel = b"inert synthetic sentinel\n";
        std::fs::write(protected.join("auth.json"), sentinel).unwrap();
        let path = root.path().join("nomination.toml");
        let home = serde_json::to_string(&protected.to_string_lossy()).unwrap();
        let contents = format!("{}\n[codex]\nhome = {home}\n", nomination());
        std::fs::write(&path, &contents).unwrap();
        let settings = r#"{"session_listen_seconds":3,"session_max_seconds":30}"#;
        let observed = observed_config(&path, &protected, settings, "real");
        assert_eq!(observed["status"], 0);
        assert_eq!(observed["stderr"], "");
        assert_eq!(observed["accesses"], serde_json::json!([]));
        let output: serde_json::Value = serde_json::from_str(observed["stdout"].as_str().unwrap()).unwrap();
        voice::validate(
            &contents,
            output["toml"].as_str().unwrap(),
            &serde_json::from_str(settings).unwrap(),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), contents);
        assert_eq!(std::fs::read(protected.join("auth.json")).unwrap(), sentinel);
        assert_eq!(std::fs::read_dir(protected).unwrap().count(), 1);
    }
}
