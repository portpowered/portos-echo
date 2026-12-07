//! T3: replay release selection and installation using the README's Linux examples.
use super::{Fixture, Result, digest};
use echo_setup::{cli::VERSION, integrity::selected_checksum};
use flate2::{Compression, write::GzEncoder};
use serde_json::Value;
use std::{fs, os::unix::fs::symlink, path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::Command,
};

#[path = "quickstart_readme.rs"]
mod readme;

const LEGACY_VERSION: &str = "0.1.1";
const RUNAS: &str = "test -x /data/local/hassmic/runas";
const ROOT_CHECK: &str = "id -ru && id -u";
/// The Quick start's bootstrap installs a format 2 release; only the legacy route reads `MANIFEST` by hand.
const NATIVE_FORMAT: u64 = 2;

struct ReleaseKit {
    dir: PathBuf,
    tag: String,
}

impl ReleaseKit {
    fn new(fixture: &Fixture, version: &str, manifest_version: &str, format: u64) -> Result<Self> {
        let tag = format!("v{version}");
        let dir = fixture.0.join(&tag);
        fs::create_dir(&dir)?;
        let executable = format!("echo-setup-{version}-linux-x86_64");
        let binary = env!("CARGO_BIN_EXE_echo-setup");
        symlink(binary, dir.join(&executable))?;
        let archive = format!("echo-{version}-armv7.tar.gz");
        let bytes = bundle_archive(fixture, manifest_version, format)?;
        fs::write(dir.join(&archive), &bytes)?;
        fs::write(
            dir.join("SHA256SUMS"),
            format!(
                "{}  {archive}\n{}  {executable}\n",
                digest(&bytes),
                digest(&fs::read(binary)?)
            ),
        )?;
        Ok(Self { dir, tag })
    }

    fn verify(&self) -> Result<VerifiedRelease<'_>> {
        let version = self.tag.strip_prefix('v').ok_or("invalid tag")?;
        let quick_start = readme::quick_start()?;
        let legacy = legacy_section(quick_start)?;
        let manifest_command = readme::example(legacy, "tar ", version)?;
        let archive = &manifest_command[2];
        assert_eq!(archive, &format!("echo-{version}-armv7.tar.gz"));
        let sums = fs::read_to_string(self.dir.join("SHA256SUMS"))?;
        let bytes = self.checked_read(&sums, archive)?;
        let output = std::process::Command::new("/usr/bin/tar")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .current_dir(&self.dir)
            .args(&manifest_command[1..])
            .output()?;
        if !output.status.success() {
            return Err("could not read MANIFEST".into());
        }
        let manifest: Value = serde_json::from_slice(&output.stdout)?;
        if manifest["version"] != version {
            return Err("manifest version differs from release tag".into());
        }
        let section = match manifest["format"].as_u64() {
            Some(NATIVE_FORMAT) => quick_start,
            Some(format) if format == documented_format(legacy)? => legacy,
            _ => return Err("unsupported manifest format".into()),
        };
        let argv = readme::install_command(section, version)?;
        self.checked_read(&sums, argv[0].strip_prefix("./").ok_or("invalid installer path")?)?;
        Ok(VerifiedRelease {
            kit: self,
            version,
            section,
            argv,
            archive: archive.clone(),
            bytes,
            sums,
        })
    }

    fn checked_read(&self, sums: &str, name: &str) -> Result<Vec<u8>> {
        let bytes = fs::read(self.dir.join(name))?;
        if digest(&bytes) != selected_checksum(sums, name).map_err(|_| "missing or invalid checksum row")? {
            return Err("checksum mismatch".into());
        }
        Ok(bytes)
    }
}

struct VerifiedRelease<'a> {
    kit: &'a ReleaseKit,
    version: &'a str,
    section: &'a str,
    argv: Vec<String>,
    archive: String,
    bytes: Vec<u8>,
    sums: String,
}

fn legacy_section(quick_start: &str) -> Result<&'static str> {
    let (link, _) = quick_start
        .split_once("](#1-root-your-echo-and-install-hassmic)")
        .ok_or("Quick start is missing the legacy installation link")?;
    assert!(link.ends_with("[Root your Echo and install hassmic"));
    let (_, section) = readme::README
        .split_once("### 1. Root your Echo and install hassmic")
        .ok_or("README is missing the legacy installation heading")?;
    let (section, _) = section
        .split_once("\n### ")
        .ok_or("README is missing the heading after legacy installation")?;
    Ok(section)
}

fn documented_format(section: &str) -> Result<u64> {
    Ok(readme::example(section, "\"format\": ", "")?[1].parse()?)
}

fn select(kits: &[ReleaseKit]) -> Result<Option<VerifiedRelease<'_>>> {
    let quick_start = readme::quick_start()?;
    let mut verified = kits.iter().filter_map(|kit| kit.verify().ok());
    let Some(first) = verified.next() else {
        return Ok(None);
    };
    if first.section == quick_start {
        return Ok(Some(first));
    }
    Ok(verified.find(|release| release.section == quick_start).or(Some(first)))
}

fn bundle_archive(fixture: &Fixture, version: &str, format: u64) -> Result<Vec<u8>> {
    let bundle = fixture.bundle()?;
    let mut manifest: Value = serde_json::from_slice(&fs::read(bundle.join("MANIFEST"))?)?;
    manifest["version"] = version.into();
    manifest["format"] = format.into();
    if format == 2 {
        let files = manifest["files"].as_object_mut().ok_or("missing fixture files")?;
        files.retain(|name, _| !name.starts_with("apk/") && !name.starts_with("scripts/echo-install"));
        manifest["components"] = serde_json::json!({"echo_screen": {"sha256": digest(b"synthetic APK")}});
    }
    let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for name in manifest["files"].as_object().ok_or("missing fixture files")?.keys() {
        tar.append_path_with_name(bundle.join(name), name)?;
    }
    let bytes = serde_json::to_vec(&manifest)?;
    let mut header = tar::Header::new_ustar();
    header.set_size(bytes.len() as u64);
    header.set_mode(0o644);
    tar.append_data(&mut header, "MANIFEST", bytes.as_slice())?;
    Ok(tar.into_inner()?.finish()?)
}

async fn serve(listener: &TcpListener, request: &str, status: &str, bytes: &[u8]) -> Result {
    let (socket, _) = listener.accept().await?;
    let mut stream = BufReader::new(socket);
    let mut line = String::new();
    stream.read_line(&mut line).await?;
    assert_eq!(line.trim_end(), request);
    loop {
        line.clear();
        if stream.read_line(&mut line).await? == 0 || line == "\r\n" {
            break;
        }
    }
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    stream.get_mut().write_all(response.as_bytes()).await?;
    stream.get_mut().write_all(bytes).await?;
    Ok(())
}

async fn mirror(listener: &TcpListener, release: &VerifiedRelease<'_>) -> Result {
    for (name, bytes) in [
        ("SHA256SUMS", release.sums.as_bytes()),
        (&release.archive, &release.bytes),
    ] {
        let request = format!("GET /{}/{name} HTTP/1.1", release.kit.tag);
        serve(listener, &request, "200 OK", bytes).await?;
    }
    Ok(())
}

async fn refuse_policy(listener: &TcpListener, native: bool) -> Result {
    if native {
        let request = "CONNECT github.com:443 HTTP/1.1"; // lint-rules: allow-literal inert expected CONNECT line; the fake proxy replies 403 and opens no connection
        serve(listener, request, "403 Forbidden", b"").await?;
    }
    Ok(())
}

fn loopback_url(listener: &TcpListener) -> Result<reqwest::Url> {
    let mut url = reqwest::Url::parse("http://127.0.0.1")?;
    url.set_port(Some(listener.local_addr()?.port()))
        .map_err(|()| "invalid loopback port")?;
    Ok(url)
}

async fn execute(fixture: &Fixture, release: &VerifiedRelease<'_>) -> Result<std::process::Output> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let proxy = TcpListener::bind("127.0.0.1:0").await?;
    let native = release.section == readme::quick_start()?;
    let mut command = Command::new(release.kit.dir.join(&release.argv[0]));
    command
        .current_dir(&release.kit.dir)
        .env_clear()
        .env("PATH", &fixture.0)
        .env("ECHO_SETUP_TEST_ROOT", &fixture.0)
        .env("HTTPS_PROXY", loopback_url(&proxy)?.as_str())
        .env("NO_PROXY", "127.0.0.1")
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .args(&release.argv[1..])
        .args(["--adb", env!("CARGO_BIN_EXE_echo-setup-test-adb")])
        .args(["--release-base", loopback_url(&listener)?.as_str()])
        .arg("--json");
    if !native {
        // The Cargo executable stands in for the historical build with this embedded version.
        command.args(["--version", release.version]);
    }
    let run = async { Ok(command.output().await?) };
    let (output, (), ()) = tokio::time::timeout(Duration::from_secs(12), async {
        tokio::try_join!(run, mirror(&listener, release), refuse_policy(&proxy, native))
    })
    .await??;
    Ok(output)
}

fn pushes(ledger: &[Vec<String>]) -> Vec<(usize, &str)> {
    ledger
        .iter()
        .enumerate()
        .filter(|(_, args)| args.get(2).is_some_and(|arg| arg == "push"))
        .map(|(index, args)| (index, args[4].as_str()))
        .collect()
}

#[tokio::test]
async fn t3_quickstart_release_compat_prefers_verified_native_and_reaches_policy() -> Result {
    let fixture = Fixture::without_setup()?;
    // Put the legacy Latest entry first to exercise the format preference.
    let kits = [
        ReleaseKit::new(&fixture, LEGACY_VERSION, LEGACY_VERSION, 1)?,
        ReleaseKit::new(&fixture, VERSION, VERSION, 2)?,
    ];
    let release = select(&kits)?.ok_or("no verified release")?;
    assert_eq!(release.version, VERSION);
    fs::write(fixture.0.join("no-hassmic"), "")?;
    fs::write(fixture.0.join("capture-a2"), "")?;
    let output = execute(&fixture, &release).await?;
    let result = super::private_output(&output)?;
    assert_eq!(output.status.code(), Some(1), "{result}");
    assert_eq!(result["error"], "magiskpolicy_download_failed");
    let ledger = fixture.ledger()?;
    assert_eq!(ledger[0], ["devices"]);
    assert_eq!(ledger[2].last().map(String::as_str), Some(ROOT_CHECK));
    assert_eq!(
        ledger.last().and_then(|call| call.last()).map(String::as_str),
        Some("sh -s -- --device install-capacity a2")
    );
    assert!(!ledger.iter().flatten().any(|arg| arg == RUNAS));
    assert_eq!(pushes(&ledger).len(), 0);
    Ok(())
}

#[tokio::test]
async fn t3_quickstart_release_compat_legacy_requires_hassmic_before_transfer() -> Result {
    for ready in [true, false] {
        let fixture = Fixture::new()?;
        let kits = [ReleaseKit::new(&fixture, LEGACY_VERSION, LEGACY_VERSION, 1)?];
        let release = select(&kits)?.ok_or("no verified release")?;
        assert_eq!(release.version, LEGACY_VERSION);
        let section = release.section;
        let (prerequisites, _) = section.split_once("./echo-setup-").ok_or("missing legacy command")?;
        assert!(prerequisites.contains("`scripts/setup.sh athena` to install"));
        assert!(prerequisites.contains("`/data/local/hassmic/hassmic.conf` over root adb and reboot"));
        if ready {
            fs::write(fixture.0.join("link-state"), "linked")?;
            fs::write(
                fixture.0.join("status"),
                format!(
                    "version_current={LEGACY_VERSION}\nversion_previous=null\nprocess=running\nprocess_user=nobody\nuptime_seconds=1\nhassmic_link=connected\n"
                ),
            )?;
        } else {
            fs::write(fixture.0.join("no-hassmic"), "")?;
        }
        let output = execute(&fixture, &release).await?;
        assert_legacy(&fixture, &output, ready)?;
    }
    Ok(())
}

fn assert_legacy(fixture: &Fixture, output: &std::process::Output, ready: bool) -> Result {
    let result = super::private_output(output)?;
    assert_eq!(output.status.code(), Some(i32::from(!ready)), "{result}");
    let ledger = fixture.ledger()?;
    let runas = ledger
        .iter()
        .position(|call| call.last().is_some_and(|arg| arg == RUNAS));
    let probe = runas.ok_or("missing hassmic readiness probe")?;
    let transfers = pushes(&ledger);
    if ready {
        assert_eq!(result["ok"], true);
        assert_eq!(result["version"], LEGACY_VERSION);
        let [(adapter, adapter_path), (archive, archive_path)] = transfers.as_slice() else {
            return Err("expected two legacy pushes".into());
        };
        assert!(probe < *adapter && adapter < archive);
        assert!(adapter_path.ends_with("/adapter.sh") && archive_path.ends_with("/archive.tar.gz"));
    } else {
        assert_eq!(result["ok"], false);
        assert_eq!(result["error"], "hassmic_required");
        assert_eq!(probe + 1, ledger.len());
        assert_eq!(transfers.len(), 0);
    }
    Ok(())
}

#[test]
fn t3_quickstart_release_compat_refuses_unverified_candidates() -> Result {
    let fixture = Fixture::without_setup()?;
    let wrong_version = ReleaseKit::new(&fixture, VERSION, LEGACY_VERSION, 2)?;
    let legacy = ReleaseKit::new(&fixture, LEGACY_VERSION, LEGACY_VERSION, 1)?;
    let unknown_format = ReleaseKit::new(&fixture, "9.0.0", "9.0.0", 3)?;
    let kits = [wrong_version, unknown_format, legacy];
    assert_eq!(
        kits[0]
            .verify()
            .err()
            .ok_or("accepted wrong manifest version")?
            .to_string(),
        "manifest version differs from release tag"
    );
    assert_eq!(
        kits[1].verify().err().ok_or("accepted unknown format")?.to_string(),
        "unsupported manifest format"
    );
    assert!(select(&kits[..2])?.is_none());
    assert_eq!(select(&kits)?.map(|release| release.version), Some(LEGACY_VERSION));
    assert!(select(&[])?.is_none());

    let archive = kits[2].dir.join(format!("echo-{LEGACY_VERSION}-armv7.tar.gz"));
    fs::write(archive, b"corrupt archive")?;
    assert_eq!(
        kits[2].verify().err().ok_or("accepted corrupt archive")?.to_string(),
        "checksum mismatch"
    );
    assert!(select(&kits)?.is_none());
    assert_eq!(fixture.ledger()?.len(), 0);
    Ok(())
}
