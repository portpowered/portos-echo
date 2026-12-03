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
const API_TMP_CAPABILITY: &[u8] = b"PORTOS_ECHO_A2_PRIVATE_CARRY_API_KEY_TMP_V3";
const LAB_CAPABILITY: &[u8] = b"PORTOS_ECHO_A2_LAB_RESIDUE_V1";
const TMP_PRUNED: [&str; 2] = ["codex-home/tmp_pruned", "codex-home-api-key/tmp_pruned"];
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
    tmp_pruned: [bool; 2],
    lab_stopped: bool,
}

impl Observation {
    fn parse(frame: &str, use_filtered: bool) -> Option<Self> {
        let mut fields = [None; FIELDS.len()];
        let mut lab_stopped = false;
        let mut tmp_pruned = [false; 2];
        for line in frame.strip_suffix('\n')?.split('\n') {
            let (name, value) = line.split_once('=')?;
            if name == "lab_residue" {
                if value != "stopped" || lab_stopped || tmp_pruned.contains(&true) || fields.contains(&None) {
                    return None;
                }
                lab_stopped = true;
                continue;
            }
            if let Some(index) = TMP_PRUNED.iter().position(|marker| *marker == name) {
                if value != "1" || tmp_pruned[index..].contains(&true) {
                    return None;
                }
                tmp_pruned[index] = true;
                continue;
            }
            let index = FIELDS.iter().position(|field| *field == name)?;
            if lab_stopped || tmp_pruned.contains(&true) || fields[index].replace(unsigned(value)?).is_some() {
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
            lab_stopped,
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
    let capabilities = if path == InstallPath::A2 {
        capabilities(&input.bundle().root.join("bin/echo-bridge"))?
    } else {
        [false; 4]
    };
    let observed = within_budget(options, cancelled, capacity(adb, path, capabilities)).await?;
    observed.admit(release, instruct)
}

async fn capacity(adb: &Adb, path: InstallPath, [filter, tmp, api_tmp, lab]: [bool; 4]) -> Result<Observation> {
    let operation = match path {
        InstallPath::Legacy => "install-capacity legacy",
        InstallPath::A2 => "install-capacity a2",
    };
    let observed = capacity_frame(&observe(adb, operation).await?, path, filter, lab)?;
    if observed.tmp_pruned == [false; 2] {
        return Ok(observed);
    }
    let supports_tmp = filter && tmp;
    let strict_operation = match (supports_tmp, api_tmp, observed.tmp_pruned[1]) {
        (false, _, _) => "install-capacity a2 strict-tmp",
        (true, false, true) => "install-capacity a2 strict-api-tmp",
        _ => return Ok(observed),
    };
    let checked = capacity_frame(&observe(adb, strict_operation).await?, path, filter, lab)?;
    if checked.lab_stopped != observed.lab_stopped || checked.tmp_pruned[1] || (!supports_tmp && checked.tmp_pruned[0])
    {
        return Err(UNVERIFIED);
    }
    Ok(checked)
}

fn capacity_frame(frame: &str, path: InstallPath, filter: bool, lab: bool) -> Result<Observation> {
    if path == InstallPath::A2 {
        match frame {
            "lab_residue=active\n" => return Err(Failure("a2_lab_launcher_active")),
            "lab_residue=ambiguous\n" => return Err(Failure("a2_lab_residue_unverified")),
            _ => {}
        }
    }
    let observed = Observation::parse(frame, filter).ok_or(UNVERIFIED)?;
    if path != InstallPath::A2 && (observed.tmp_pruned != [false; 2] || observed.lab_stopped) {
        return Err(UNVERIFIED);
    }
    if observed.lab_stopped && !lab {
        return Err(Failure("a2_lab_residue_unsupported"));
    }
    Ok(observed)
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

fn capabilities(path: &Path) -> Result<[bool; 4]> {
    let mut file = fs::File::open(path).map_err(|_| UNVERIFIED)?;
    let markers = [FILTER_CAPABILITY, TMP_CAPABILITY, API_TMP_CAPABILITY, LAB_CAPABILITY];
    let longest = markers.iter().map(|marker| marker.len()).max().ok_or(UNVERIFIED)?;
    let mut found = [false; 4];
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
        if found == [true; 4] {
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

#[cfg(all(test, target_os = "linux"))]
pub(super) fn observe_lab_fixture(
    root: &Path,
    operation: &str,
    args: &[&str],
) -> std::io::Result<std::process::Output> {
    let lab = include_str!("../../../../scripts/echo-install-lab-residue.sh");
    let adapter = include_str!("../../../../scripts/echo-install-setup.sh");
    let mut path = root.as_os_str().to_owned();
    path.push(":/usr/bin:/bin");
    std::process::Command::new("sh")
        .args(["-c", &format!("{lab}\n{adapter}\n{operation} \"$@\""), "sh"])
        .arg(root.join("data/local"))
        .args(args)
        .env("PATH", path)
        .env("ECHO_SETUP_TEST_FREE_KIB", "1022200")
        .output()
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
        let [primary, api] = TMP_PRUNED;
        for frame in [
            FRAME.replace("disk_free_kib=65537\n", ""),
            FRAME.replace("65537", "+65537"),
            FRAME.replace("65537", "18446744073709551615"),
            FRAME.replace("carry_filtered_bytes=0", "carry_filtered_bytes=1025"),
            format!("{FRAME}disk_free_kib=65537\n"),
            format!("{FRAME}unknown=0\n"),
            format!("{FRAME}lab_residue=unknown\n"),
            format!("{FRAME}lab_residue=stopped\nlab_residue=stopped\n"),
            format!("{FRAME}codex-home/tmp_pruned=1\nlab_residue=stopped\n"),
            format!("{FRAME}lab_residue=stopped"),
            FRAME.trim_end().to_owned(),
            format!("{FRAME}{primary}=0\n"),
            format!("{FRAME}{api}=01\n"),
            format!("{primary}=1\n{FRAME}"),
            format!("{api}=1\n{FRAME}"),
            format!("{FRAME}{primary}=1\n{primary}=1\n"),
            format!("{FRAME}{api}=1\n{api}=1\n"),
            format!("{FRAME}{api}=1\n{primary}=1\n"),
        ] {
            assert!(Observation::parse(&frame, false).is_none(), "{frame}");
        }
        assert_eq!(sum([u64::MAX, 1]), Err(UNVERIFIED));
        for (suffix, markers) in [
            (format!("{primary}=1\n"), [true, false]),
            (format!("{api}=1\n"), [false, true]),
            (format!("{primary}=1\n{api}=1\n"), [true, true]),
        ] {
            let observed = Observation::parse(&format!("{FRAME}{suffix}"), true).expect("pruned frame");
            assert_eq!(observed.tmp_pruned, markers);
            assert_eq!(observed.carried, 0);
        }
    }

    #[test]
    fn disk_preflight_recognizes_exact_capability_across_read_boundaries()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let scratch = super::super::Scratch::create().map_err(|_| "disk preflight scratch")?;
        let path = scratch.0.join("candidate");
        for (index, marker) in [FILTER_CAPABILITY, TMP_CAPABILITY, API_TMP_CAPABILITY, LAB_CAPABILITY]
            .into_iter()
            .enumerate()
        {
            let mut image = vec![0; 8191];
            image.extend_from_slice(marker);
            let mut expected = [false; 4];
            expected[index] = true;
            fs::write(&path, &image)?;
            assert_eq!(capabilities(&path), Ok(expected));
            fs::write(&path, &image[..image.len() - 1])?;
            assert_eq!(capabilities(&path), Ok([false; 4]));
        }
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

    #[test]
    fn disk_preflight_requires_exact_residue_status_and_candidate_support() {
        let frame = format!("{FRAME}lab_residue=stopped\ncodex-home/tmp_pruned=1\n");
        let stopped = capacity_frame(&frame, InstallPath::A2, false, true).expect("stopped frame");
        assert!(stopped.lab_stopped && stopped.tmp_pruned == [true, false]);
        assert_eq!(
            capacity_frame(&frame, InstallPath::A2, false, false).err(),
            Some(Failure("a2_lab_residue_unsupported"))
        );
        assert_eq!(
            capacity_frame(&frame, InstallPath::Legacy, false, false).err(),
            Some(UNVERIFIED)
        );
        for (status, error) in [
            ("active", "a2_lab_launcher_active"),
            ("ambiguous", "a2_lab_residue_unverified"),
        ] {
            let refusal = format!("lab_residue={status}\n");
            let actual = capacity_frame(&refusal, InstallPath::A2, false, true);
            assert_eq!(actual.err(), Some(Failure(error)));
            let legacy = capacity_frame(&refusal, InstallPath::Legacy, false, false);
            assert_eq!(legacy.err(), Some(UNVERIFIED));
            assert!(Observation::parse(&format!("{FRAME}{refusal}"), false).is_none());
        }
    }
}
