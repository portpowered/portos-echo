use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

use echo_boot::{Digest, Result, reconcile_screen};

use super::{command_io, device_io::DeviceIo, layout_io};

const SCREEN: &str = "org.portos.echoscreen";
const INSTALL: &str = "install staged screen APK";
const STAGE: &str = "stage embedded screen APK";
const HASH_STAGE: &str = "hash staged screen APK";
const INSTALL_LIMIT: Duration = Duration::from_secs(30);

#[cfg(target_os = "android")]
pub(crate) fn installed_screen_signer() -> Result<Option<[u8; 32]>> {
    use std::io::Read as _;

    const READ: &str = "read installed screen APK";
    let device = DeviceIo::open()?;
    let state = device.journal.parent().ok_or("missing screen state directory")?;
    let _lock = ScreenLock::acquire(state)?;
    let Some(path) = device.installed_apk()? else {
        return Ok(None);
    };
    let file = layout_io::apk_file(&path, false)?.ok_or(READ)?;
    let limit = u64::from(crate::screen_apk::APK_LIMIT);
    let mut apk = Vec::new();
    file.take(limit + 1).read_to_end(&mut apk).map_err(|_| READ)?;
    if apk.len() as u64 > limit {
        return Err(READ);
    }
    crate::screen_apk::screen_signer(&apk).map(Some)
}

impl DeviceIo {
    pub(in crate::boot) fn prepare_screen(
        &self,
        apk: Result<Option<Vec<u8>>>,
        log: impl FnMut(&'static str),
    ) -> Result<()> {
        self.reconcile_apk(apk, || self.launch_screen(None), log)
    }

    #[cfg(any(target_os = "android", all(test, target_os = "linux")))]
    pub(in crate::boot) fn prepare_paired_screen(
        &self,
        apk: Vec<u8>,
        url: &echo_contracts::secret::Secret<String>,
        log: impl FnMut(&'static str),
    ) -> Result<()> {
        self.reconcile_apk(
            Ok(Some(apk)),
            || {
                self.command(
                    "pm",
                    &["grant", "--user", "0", SCREEN, "android.permission.CAMERA"],
                    "grant installed screen camera permission",
                )?;
                self.launch_screen(Some(url.expose()))
            },
            log,
        )
    }

    fn reconcile_apk(
        &self,
        apk: Result<Option<Vec<u8>>>,
        launch: impl FnOnce() -> Result<()>,
        log: impl FnMut(&'static str),
    ) -> Result<()> {
        let journal_dir = self.journal.parent().ok_or("missing screen state directory")?;
        let _lock = ScreenLock::acquire(journal_dir)?;
        let stage = stage_path(&self.apk);
        remove_stage(&stage)?;
        let installed = self.installed_apk()?;
        let wanted = match &apk {
            Ok(Some(bytes)) => layout_io::hash(bytes.as_slice(), HASH_STAGE).map(Some),
            Ok(None) => self.legacy_digest(),
            Err(error) => Err(*error),
        };
        reconcile_screen(
            installed.as_deref().map(|path| move || installed_digest(path)),
            wanted,
            |digest| match apk? {
                Some(bytes) => {
                    self.install_screen(&Staged::write(stage, &bytes, digest)?.0)?;
                    self.confirm_installed(digest)
                }
                None => self.install_screen(&self.apk),
            },
            launch,
            log,
        )
    }

    fn legacy_digest(&self) -> Result<Option<Digest>> {
        layout_io::apk_file(&self.apk, true)?
            .map(|file| layout_io::hash(file, HASH_STAGE))
            .transpose()
    }

    fn installed_apk(&self) -> Result<Option<PathBuf>> {
        const LOCATE: &str = "locate installed screen APK";
        let output = self.command("pm", &["list", "packages", "--user", "0", SCREEN], LOCATE)?;
        let mut found = false;
        for line in output.lines() {
            let name = line.strip_prefix("package:").ok_or(LOCATE)?;
            if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._".contains(&b)) {
                return Err(LOCATE);
            }
            found |= name == SCREEN;
        }
        if !found {
            return Ok(None);
        }
        let output = self.command("pm", &["path", "--user", "0", SCREEN], LOCATE)?;
        let paths = output
            .lines()
            .map(|line| {
                let path = Path::new(line.strip_prefix("package:").ok_or(LOCATE)?);
                (path.is_absolute() && path.extension().is_some_and(|ext| ext == "apk"))
                    .then_some(path)
                    .ok_or(LOCATE)
            })
            .collect::<Result<Vec<_>>>()?;
        if let [path] = paths.as_slice() {
            return Ok(Some(path.to_path_buf()));
        }
        let mut bases = paths.into_iter().filter(|path| path.ends_with("base.apk"));
        match (bases.next(), bases.next()) {
            (Some(path), None) => Ok(Some(path.to_path_buf())),
            _ => Err(LOCATE),
        }
    }

    fn install_screen(&self, path: &Path) -> Result<()> {
        let tool = self.commands.find("pm")?.ok_or(INSTALL)?;
        let path = path.to_str().ok_or(INSTALL)?;
        let output = command_io::run_bounded(
            &self.runtime,
            &tool,
            &["install", "-r", path],
            None,
            INSTALL,
            INSTALL_LIMIT,
        )?;
        (output.trim() == "Success").then_some(()).ok_or(INSTALL)
    }

    fn confirm_installed(&self, expected: &Digest) -> Result<()> {
        let actual = self.installed_apk()?.as_deref().map(installed_digest).transpose()?;
        (actual.as_ref() == Some(expected))
            .then_some(())
            .ok_or("confirm installed screen APK digest")
    }

    fn launch_screen(&self, url: Option<&str>) -> Result<()> {
        const LAUNCH: &str = "launch installed screen activity";
        let mut args = vec![
            "start",
            "-W",
            "--user",
            "0",
            "-n",
            "org.portos.echoscreen/.MainActivity",
        ];
        if let Some(url) = url {
            args.extend(["--es", "url", url]);
        }
        let output = self.command("am", &args, LAUNCH)?;
        output
            .lines()
            .any(|line| line == "Status: ok")
            .then_some(())
            .ok_or(LAUNCH)
    }
}

fn installed_digest(path: &Path) -> Result<Digest> {
    let file = layout_io::apk_file(path, false)?.ok_or("read installed screen APK")?;
    layout_io::hash(file, "hash installed screen APK")
}

fn stage_path(legacy: &Path) -> PathBuf {
    legacy.with_file_name(".screen-stage.apk")
}

pub(super) fn clean_stage(state: &Path, legacy: &Path) -> Result<()> {
    let _lock = ScreenLock::acquire(state)?;
    remove_stage(&stage_path(legacy))
}

struct ScreenLock(File);

impl ScreenLock {
    fn acquire(state: &Path) -> Result<Self> {
        layout_io::lock_state(&state.join("screen.lock")).map(Self)
    }
}

impl Drop for ScreenLock {
    fn drop(&mut self) {
        // A concurrent fork can hold the file until exec even with CLOEXEC.
        let _ = self.0.unlock();
    }
}

fn remove_stage(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("clean staged screen APK"),
    }
}

struct Staged(PathBuf);

impl Staged {
    fn write(path: PathBuf, bytes: &[u8], digest: &Digest) -> Result<Self> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&path)
            .map_err(|_| STAGE)?;
        let staged = Self(path);
        file.write_all(bytes).map_err(|_| STAGE)?;
        let file = layout_io::apk_file(&staged.0, true)?.ok_or(STAGE)?;
        if layout_io::hash(file, HASH_STAGE)? != *digest {
            return Err("verify staged screen APK digest");
        }
        Ok(staged)
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if let Err(stage) = remove_stage(&self.0) {
            super::device_io::log(stage);
        }
    }
}
