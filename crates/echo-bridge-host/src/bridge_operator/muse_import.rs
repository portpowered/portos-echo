//! `import-muse`: admit an SDK pairing into the bridge's private Muse state.
//! Run as the bridge user while the bridge is stopped; it never prints the pairing.
use crate::{Error, bridge_muse::PAIRING};
use echo_config::BridgeConfig;
use echo_svc_muse::ServiceError;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};

/// Larger than any pairing the link accepts; the link refuses the rest.
const LIMIT: u64 = 1 << 20;

pub struct ImportMuse {
    config: PathBuf,
    path: PathBuf,
}

impl ImportMuse {
    /// # Errors
    /// Rejects anything but one `--config PATH` and one `--path PATH`.
    pub fn parse(args: &[String]) -> Result<Self, Error> {
        let mut config = None;
        let mut path = None;
        let mut flags = args.iter();
        while let Some(flag) = flags.next() {
            match flag.as_str() {
                "--config" => super::value(&mut config, flags.next())?,
                "--path" => super::value(&mut path, flags.next())?,
                _ => return Err(Error::Input),
            }
        }
        Ok(Self {
            config: config.ok_or(Error::Input)?.into(),
            path: path.ok_or(Error::Input)?.into(),
        })
    }

    /// Copy the link fields of the pairing at `--path` into `muse.state_dir` with a fresh link key.
    /// The source file is left for the operator to delete.
    /// # Errors
    /// Returns a fixed diagnostic; never the pairing's contents.
    pub fn execute(&self, out: &mut impl Write) -> Result<(), Error> {
        let config = BridgeConfig::load(&self.config).map_err(|error| Error::PromptConfig(error.to_string()))?;
        let muse = config
            .muse
            .ok_or(Error::Prompt("muse.state_dir: not configured; Muse stays off"))?;
        let upstream = read(&self.path)?;
        crate::bridge_private::directory(&muse.state_dir)
            .map_err(|_| Error::Prompt("muse.state_dir: cannot create the private directory"))?;
        echo_svc_muse::import_pairing(&muse.state_dir.join(PAIRING), &upstream).map_err(|error| {
            Error::Prompt(match error {
                ServiceError::Storage => "muse.state_dir: cannot write the private pairing",
                _ => "muse pairing refused: expected an SDK pairing file, a private state_dir and a stopped bridge",
            })
        })?;
        writeln!(out, "Muse pairing imported. Restart echo-bridge to connect.").map_err(|_| Error::Control)
    }
}

fn read(path: &Path) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(LIMIT).read_to_end(&mut bytes))
        .map_err(|_| Error::Prompt("muse pairing: cannot read --path"))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(text: &str) -> Vec<String> {
        text.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn import_muse_takes_exactly_one_config_and_one_path() {
        let parsed = ImportMuse::parse(&args("--path upstream.json --config bridge.toml")).unwrap();
        assert_eq!(parsed.config, Path::new("bridge.toml"));
        assert_eq!(parsed.path, Path::new("upstream.json"));
        for refused in [
            "",
            "--config bridge.toml",
            "--path upstream.json",
            "--config a --config b --path p",
            "--config a --path p --path q",
            "--config a --path --browser",
            "--config a --path p extra",
        ] {
            assert!(ImportMuse::parse(&args(refused)).is_err(), "{refused}");
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn import_muse_admits_a_fake_pairing_into_the_state_dir() {
        let fake = echo_svc_muse::fake::FakeMuse::start().await.unwrap();
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state/muse");
        let base = include_str!("../../../../examples/bridge.example.toml");
        let config = root.path().join("bridge.toml");
        std::fs::write(&config, base).unwrap();
        let upstream = root.path().join("upstream.json");
        std::fs::write(&upstream, fake.upstream_pairing()).unwrap();
        let import = ImportMuse {
            config: config.clone(),
            path: upstream.clone(),
        };
        let mut out = Vec::new();
        assert!(matches!(import.execute(&mut out), Err(Error::Prompt(_))));
        std::fs::write(&config, format!("{base}\n[muse]\nstate_dir='{}'\n", state.display())).unwrap();
        import.execute(&mut out).unwrap();
        assert_eq!(out, b"Muse pairing imported. Restart echo-bridge to connect.\n");
        assert!(state.join(PAIRING).exists());
        std::fs::write(&upstream, b"{}").unwrap();
        assert!(matches!(import.execute(&mut Vec::new()), Err(Error::Prompt(_))));
    }
}
