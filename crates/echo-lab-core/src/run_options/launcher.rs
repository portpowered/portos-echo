//! The on-device launcher: how a bridge on the Echo is started, stopped and read, as named by the
//! nominated launcher file. Options validate it; the device driver's `Remote` runs it over adb.

pub const INVALID: &str = "device: invalid on-device launcher";
// Group input (AID_INPUT 1004) lets the bridge read the camera shutter evdev node
// (docs/adr/0033-native-camera-shutter.md). The older `3990,inet` spelling is still
// accepted from a lab config and normalizes to this identity.
pub const IDENTITY: &str = "/data/local/hassmic/runas nobody 3990,inet,input";
pub const ROOT_REFUSAL: &str = "device: on-device launcher must run as nobody, not root";

fn process() -> String {
    "echo-bridge".into()
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launcher {
    pub private_dir: String,
    pub config: String,
    pub trace: String,
    pub hassmic_log: String,
    #[serde(default = "process")]
    pub process: String,
    #[serde(default)]
    pub run_as: String,
    pub binary: Option<String>,
    pub start: Option<Vec<String>>,
    pub stop: Option<Vec<String>>,
}

fn word(text: &str, extra: &[u8]) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte) || extra.contains(&byte))
}

// Paths are substituted into device shell commands, so only inert characters pass.
#[must_use]
pub fn device_path(path: &str) -> bool {
    path.len() <= 200
        && path.starts_with('/')
        && !path.ends_with('/')
        && !path.contains("//")
        && path[1..].split('/').all(|part| part != ".." && word(part, b""))
}

impl Launcher {
    /// # Errors
    /// The flags do not select on-device mode coherently, or the launcher file is invalid.
    pub fn select(path: Option<&String>, bridge: bool, real: bool) -> Result<Option<Self>, String> {
        let Some(path) = path else {
            return Ok(None);
        };
        if bridge || !real {
            return Err(
                "device: --device-bridge replaces --bridge and requires --bridge-config with --live real".into(),
            );
        }
        let bytes = std::fs::read(path).map_err(|_| INVALID)?;
        if bytes.len() > 65_536 {
            return Err(INVALID.into());
        }
        let launcher: Self = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        launcher.validate()?;
        Ok(Some(launcher))
    }

    fn validate(&self) -> Result<(), String> {
        let identity: Vec<_> = self.run_as.split_whitespace().collect();
        if matches!(
            identity.as_slice(),
            ["runas" | "/data/local/hassmic/runas", "root" | "0", ..]
        ) {
            return Err(ROOT_REFUSAL.into());
        }
        let inside = |path: &str| {
            device_path(path)
                && path
                    .strip_prefix(&self.private_dir)
                    .is_some_and(|rest| rest.starts_with('/'))
        };
        let commands = match (&self.binary, &self.start, &self.stop) {
            (Some(binary), None, None) => device_path(binary),
            (None, Some(start), Some(stop)) => [start, stop].iter().all(|args| {
                matches!(args.as_slice(), [kind, payload] if kind == "shell" && !payload.is_empty() && !payload.contains('\''))
            }),
            _ => false,
        };
        let identity = identity.is_empty()
            || matches!(
                identity.as_slice(),
                [
                    "runas" | "/data/local/hassmic/runas",
                    "nobody",
                    "3990,inet,input" | "3990,inet"
                ]
            );
        if device_path(&self.private_dir)
            && inside(&self.config)
            && inside(&self.trace)
            && device_path(&self.hassmic_log)
            && word(&self.process, b"")
            && self.process.len() <= 15
            && identity
            && commands
        {
            Ok(())
        } else {
            Err(INVALID.into())
        }
    }

    #[must_use]
    pub fn prefix() -> String {
        format!("{IDENTITY} ")
    }

    fn fill(&self, text: &str) -> String {
        text.replace("{private_dir}", &self.private_dir)
            .replace("{config}", &self.config)
            .replace("{trace}", &self.trace)
            .replace("{binary}", self.binary.as_deref().unwrap_or_default())
    }

    /// The adb command for a nominated start or stop, or for the driver's default payload.
    #[must_use]
    pub fn command(&self, nominated: Option<&Vec<String>>, default: &str) -> Vec<String> {
        let payload = nominated.map_or(default, |args| args[1].as_str());
        vec![
            "shell".into(),
            format!("{}sh -c '{}'", Self::prefix(), self.fill(payload)),
        ]
    }
}
