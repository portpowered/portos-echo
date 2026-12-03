//! Read-only storage admission for a fresh device install.
use super::Input;
use crate::{
    Cancellation, Failure, Result,
    adb::Adb,
    cli::{InstallPath, Options},
};
use std::{fs, future::Future, io::Read as _, path::Path, time::Duration};

const MIB: u64 = 1024 * 1024;
const MARGIN: u64 = 64 * MIB;
const UNVERIFIED: Failure = Failure("device_space_unverified");
const FILTER_CAPABILITY: &[u8] = b"PORTOS_ECHO_A2_PRIVATE_CARRY_FILTER_V1";
const TMP_CAPABILITY: &[u8] = b"PORTOS_ECHO_A2_PRIVATE_CARRY_TMP_V2";
const TMP_PRUNED: &str = "codex-home/tmp_pruned";
const FIELDS: [&str; 8] = [
    "disk_free_kib",
    "carry_present_bytes",
    "carry_filtered_bytes",
    "codex-home/.tmp_bytes",
    "codex-home/cache_bytes",
    "codex-home/logs_*.sqlite_bytes",
    "bridge.log_rotations_bytes",
    "bridge.trace_rotations_bytes",
];
const CLASSES: [&str; 5] = [
    "codex-home/.tmp",
    "codex-home/cache",
    "codex-home/logs_*.sqlite (including sidecars)",
    "bridge.log rotations",
    "bridge.trace rotations",
];

struct Observation {
    available: u64,
    carried: u64,
    classes: [u64; 5],
    tmp_pruned: bool,
}

impl Observation {
    fn parse(frame: &str, use_filtered: bool) -> Option<Self> {
        let mut fields = [None; FIELDS.len()];
        let mut tmp_pruned = false;
        let mut lines = frame.lines().peekable();
        while let Some(line) = lines.next() {
            let (name, value) = line.split_once('=')?;
            if name == TMP_PRUNED {
                if value != "1" || lines.peek().is_some() {
                    return None;
                }
                tmp_pruned = true;
                continue;
            }
            let index = FIELDS.iter().position(|field| *field == name)?;
            if fields[index].replace(unsigned(value)?).is_some() {
                return None;
            }
        }
        let [
            Some(kib),
            Some(carried),
            Some(filtered),
            Some(tmp),
            Some(cache),
            Some(sqlite),
            Some(log),
            Some(trace),
        ] = fields
        else {
            return None;
        };
        if filtered > carried {
            return None;
        }
        Some(Self {
            available: kib.checked_mul(1024)?,
            carried: if use_filtered { filtered } else { carried },
            classes: [tmp, cache, sqlite, log, trace],
            tmp_pruned,
        })
    }

    fn admit(&self, release: u64, mut instruct: impl FnMut(&str) -> Result<()>) -> Result<()> {
        let required = sum([release, self.carried, MARGIN])?;
        if self.available >= required {
            return Ok(());
        }
        instruct(&format!(
            "Install needs {} MiB on /data; {} MiB available.",
            required.div_ceil(MIB),
            self.available / MIB
        ))?;
        let mut classes: Vec<_> = self
            .classes
            .into_iter()
            .zip(CLASSES)
            .filter(|(bytes, _)| *bytes != 0)
            .collect();
        classes.sort_by_key(|&(bytes, _)| std::cmp::Reverse(bytes));
        if !classes.is_empty() {
            let detail: Vec<_> = classes
                .into_iter()
                .map(|(bytes, label)| format!("{label} {} MiB", bytes.div_ceil(MIB)))
                .collect();
            instruct(&format!("Regenerable space: {}.", detail.join(", ")))?;
        }
        Err(Failure("insufficient_device_space"))
    }
}

pub(super) fn unsigned(value: &str) -> Option<u64> {
    if value.bytes().all(|byte| byte.is_ascii_digit()) {
        value.parse().ok()
    } else {
        None
    }
}

pub(super) async fn free(adb: &Adb, options: &Options, cancelled: &Cancellation) -> Result<()> {
    let frame = within_budget(options, cancelled, observe(adb, "install-free")).await?;
    unsigned(frame.strip_suffix('\n').ok_or(UNVERIFIED)?)
        .and_then(|kib| kib.checked_mul(1024))
        .ok_or(UNVERIFIED)?;
    Ok(())
}

pub(super) async fn check(
    adb: &Adb,
    input: &Input,
    path: InstallPath,
    options: &Options,
    instruct: impl FnMut(&str) -> Result<()>,
    cancelled: &Cancellation,
) -> Result<()> {
    let release = release_bytes(input, path, options.config.as_deref())?;
    let [filter, tmp] = if path == InstallPath::A2 {
        capabilities(&input.bundle().root.join("bin/echo-bridge"))?
    } else {
        [false; 2]
    };
    let observed = within_budget(options, cancelled, capacity(adb, path, filter, filter && tmp)).await?;
    observed.admit(release, instruct)
}

async fn capacity(adb: &Adb, path: InstallPath, filter: bool, supports_pruned: bool) -> Result<Observation> {
    let operation = match path {
        InstallPath::Legacy => "install-capacity legacy",
        InstallPath::A2 => "install-capacity a2",
    };
    let frame = observe(adb, operation).await?;
    let observed = Observation::parse(&frame, filter).ok_or(UNVERIFIED)?;
    if !observed.tmp_pruned {
        return Ok(observed);
    }
    if path != InstallPath::A2 {
        return Err(UNVERIFIED);
    }
    if supports_pruned {
        return Ok(observed);
    }
    let strict = observe(adb, "install-capacity a2 strict-tmp").await?;
    Observation::parse(&strict, filter)
        .filter(|observation| !observation.tmp_pruned)
        .ok_or(UNVERIFIED)
}

async fn within_budget<T>(
    options: &Options,
    cancelled: &Cancellation,
    operation: impl Future<Output = Result<T>>,
) -> Result<T> {
    cancelled
        .until(async {
            let deadline = Duration::from_secs(options.timeout_seconds);
            tokio::time::timeout(deadline, operation)
                .await
                .map_err(|_| UNVERIFIED)?
        })
        .await
}

async fn observe(adb: &Adb, operation: &str) -> Result<String> {
    let (success, frame) = adb.adapter(operation).await.map_err(|_| UNVERIFIED)?;
    success.then_some(frame).ok_or(UNVERIFIED)
}

fn capabilities(path: &Path) -> Result<[bool; 2]> {
    let mut file = fs::File::open(path).map_err(|_| UNVERIFIED)?;
    let markers = [FILTER_CAPABILITY, TMP_CAPABILITY];
    let longest = FILTER_CAPABILITY.len().max(TMP_CAPABILITY.len());
    let mut found = [false; 2];
    let mut buffer = [0; 8192];
    let mut overlap = 0;
    loop {
        let size = file.read(&mut buffer[overlap..]).map_err(|_| UNVERIFIED)?;
        if size == 0 {
            return Ok(found);
        }
        let end = overlap + size;
        for (present, marker) in found.iter_mut().zip(markers) {
            *present |= buffer[..end].windows(marker.len()).any(|bytes| bytes == marker);
        }
        if found == [true; 2] {
            return Ok(found);
        }
        overlap = end.min(longest - 1);
        buffer.copy_within(end - overlap..end, 0);
    }
}

fn release_bytes(input: &Input, path: InstallPath, config: Option<&Path>) -> Result<u64> {
    let bundle = input.bundle();
    let root = &bundle.root;
    let archive = match input {
        Input::Remote(release, _) => release.bytes.len() as u64,
        Input::Offline(_) => 0,
    };
    let staged = if bundle.native {
        members(
            root,
            [
                "MANIFEST",
                "bin/echo-bridge",
                "bin/codex-app-server",
                "bin/cacert.pem",
                "examples/bridge.echo.toml",
            ],
        )?
    } else {
        tree_bytes(root)?
    };
    let promoted = match path {
        // The host stage remains until the transaction has copied NEXT, BOOT and the shared assets.
        InstallPath::A2 => sum([
            members(
                root,
                [
                    "bin/echo-bridge",
                    "bin/echo-bridge",
                    "bin/codex-app-server",
                    "bin/cacert.pem",
                ],
            )?,
            if bundle.native {
                0
            } else {
                file_bytes(&root.join("apk/echo-screen.apk"))?
            },
        ])?,
        InstallPath::Legacy => members(
            root,
            crate::integrity::REQUIRED
                .iter()
                .copied()
                .filter(|name| {
                    name.starts_with("bin/")
                        || name.starts_with("apk/")
                        || name.starts_with("scripts/")
                        || name.starts_with("examples/")
                })
                .chain(["MANIFEST"]),
        )?,
    };
    let config = config.map(file_bytes).transpose()?.unwrap_or_default();
    sum([archive, staged, promoted, config, config])
}

fn members<'a>(root: &Path, names: impl IntoIterator<Item = &'a str>) -> Result<u64> {
    names.into_iter().try_fold(0u64, |total, name| {
        total.checked_add(file_bytes(&root.join(name))?).ok_or(UNVERIFIED)
    })
}

fn file_bytes(path: &Path) -> Result<u64> {
    fs::metadata(path).map(|meta| meta.len()).map_err(|_| UNVERIFIED)
}

fn tree_bytes(root: &Path) -> Result<u64> {
    fs::read_dir(root)
        .map_err(|_| UNVERIFIED)?
        .try_fold(0u64, |total, entry| {
            let entry = entry.map_err(|_| UNVERIFIED)?;
            let kind = entry.file_type().map_err(|_| UNVERIFIED)?;
            let size = if kind.is_dir() {
                tree_bytes(&entry.path())?
            } else if kind.is_file() {
                file_bytes(&entry.path())?
            } else {
                return Err(UNVERIFIED);
            };
            total.checked_add(size).ok_or(UNVERIFIED)
        })
}

fn sum(sizes: impl IntoIterator<Item = u64>) -> Result<u64> {
    sizes
        .into_iter()
        .try_fold(0u64, |total, size| total.checked_add(size).ok_or(UNVERIFIED))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: &str = "disk_free_kib=65537\ncarry_present_bytes=1024\ncarry_filtered_bytes=0\ncodex-home/.tmp_bytes=0\ncodex-home/cache_bytes=1024\ncodex-home/logs_*.sqlite_bytes=0\nbridge.log_rotations_bytes=0\nbridge.trace_rotations_bytes=0\n";

    #[test]
    fn disk_preflight_compares_bytes_before_display_rounding() {
        let observed = Observation::parse(FRAME, false).expect("valid frame");
        assert_eq!(observed.available, MARGIN + 1024);
        assert_eq!(Observation::parse(FRAME, true).map(|value| value.carried), Some(0));
        assert_eq!(observed.admit(0, |_| unreachable!("equality admits")), Ok(()));
        let mut messages = Vec::new();
        assert_eq!(
            observed.admit(1, |message| {
                messages.push(message.to_owned());
                Ok(())
            }),
            Err(Failure("insufficient_device_space"))
        );
        assert_eq!(
            messages,
            [
                "Install needs 65 MiB on /data; 64 MiB available.",
                "Regenerable space: codex-home/cache 1 MiB."
            ]
        );
        assert_eq!(
            observed.admit(u64::MAX, |_| unreachable!("overflow fails closed")),
            Err(UNVERIFIED)
        );
    }

    #[test]
    fn disk_preflight_rejects_incomplete_invalid_or_overflowing_observations() {
        for frame in [
            FRAME.replace("disk_free_kib=65537\n", ""),
            FRAME.replace("65537", "+65537"),
            FRAME.replace("65537", "18446744073709551615"),
            FRAME.replace("carry_filtered_bytes=0", "carry_filtered_bytes=1025"),
            format!("{FRAME}disk_free_kib=65537\n"),
            format!("{FRAME}unknown=0\n"),
            format!("{FRAME}{TMP_PRUNED}=0\n"),
            format!("{FRAME}{TMP_PRUNED}=01\n"),
            format!("{TMP_PRUNED}=1\n{FRAME}"),
            format!("{FRAME}{TMP_PRUNED}=1\n{TMP_PRUNED}=1\n"),
        ] {
            assert!(Observation::parse(&frame, false).is_none(), "{frame}");
        }
        assert_eq!(sum([u64::MAX, 1]), Err(UNVERIFIED));
        let observed = Observation::parse(&format!("{FRAME}{TMP_PRUNED}=1\n"), true).expect("pruned frame");
        assert!(observed.tmp_pruned);
        assert_eq!(observed.carried, 0);
    }

    #[test]
    fn disk_preflight_recognizes_exact_capability_across_read_boundaries()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let scratch = super::super::Scratch::create().map_err(|_| "disk preflight scratch")?;
        let path = scratch.0.join("candidate");
        let mut image = vec![0; 8191];
        image.extend_from_slice(FILTER_CAPABILITY);
        image.resize(2 * 8192 - 1, 0);
        image.extend_from_slice(TMP_CAPABILITY);
        fs::write(&path, &image)?;
        assert_eq!(capabilities(&path), Ok([true, true]));
        fs::write(&path, &image[..image.len() - 1])?;
        assert_eq!(capabilities(&path), Ok([true, false]));
        fs::write(&path, TMP_CAPABILITY)?;
        assert_eq!(capabilities(&path), Ok([false, true]));
        Ok(())
    }

    #[test]
    fn disk_preflight_counts_the_archive_and_route_specific_copies()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let scratch = super::super::Scratch::create().map_err(|_| "disk preflight scratch")?;
        let root = scratch.0.join("bundle");
        for name in crate::integrity::REQUIRED.iter().copied().chain(["MANIFEST"]) {
            let path = root.join(name);
            fs::create_dir_all(path.parent().ok_or("missing member parent")?)?;
            fs::write(path, [0; 10])?;
        }
        let bundle = crate::integrity::OfflineBundle {
            root,
            native: false,
            version: "0.2.0".into(),
        };
        let offline = Input::Offline(bundle);
        assert_eq!(release_bytes(&offline, InstallPath::Legacy, None), Ok(280));
        assert_eq!(release_bytes(&offline, InstallPath::A2, None), Ok(220));
        let Input::Offline(mut bundle) = offline else {
            return Err("expected offline fixture".into());
        };
        let download = crate::release::Release {
            version: bundle.version.clone(),
            bytes: vec![0; 31],
            digest: String::new(),
        };
        bundle.native = true;
        let remote = Input::Remote(download, bundle);
        assert_eq!(release_bytes(&remote, InstallPath::A2, None), Ok(121));
        Ok(())
    }
}
