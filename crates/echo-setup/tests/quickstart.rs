//! T3 Windows quickstart: real PowerShell 5.1 and 7 run `scripts/quickstart.ps1` against a recording adb and
//! echo-setup. Prompts are scripted, the device wait is counted rather than slept, and nothing reaches a network.
#![cfg(windows)]

use echo_setup::integrity::digest;
use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;
static NEXT: AtomicU64 = AtomicU64::new(0);
const SHELLS: [&str; 2] = ["powershell.exe", "pwsh.exe"];
const SETUP: &str = "echo-setup-0.2.0-windows-x86_64.exe";
const ARCHIVE: &str = "echo-0.2.0-armv7.tar.gz";
const PASSWORD: &str = "SYNTHETIC-WIFI-PASSWORD ü \" \\";
const SSID: &str = "Home ü \"net\" \\";
const DEVICE: &str = "SYNTHETIC-DEVICE\tdevice";
const CONFIG: &str = "config ü ' ; $.toml";
const LONG_MEMBER: &str =
    "licenses/dependencies/a-crate-name-long-enough-to-push-this-member-past-the-one-hundred-byte-name-field/LICENSE";

fn wifi(fields: &Value) -> Value {
    let mut reply = json!({"type":"result", "command":"wifi", "operation":"status"});
    if let (Some(reply), Some(fields)) = (reply.as_object_mut(), fields.as_object()) {
        reply.extend(fields.clone());
    }
    json!({"out": reply.to_string(), "code": i32::from(reply["ok"] != true)})
}

fn devices(lines: &str) -> Value {
    json!({"out": format!("List of devices attached\r\n{lines}\r\n")})
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Result<Self> {
        let root = std::env::temp_dir().join(format!(
            "echo-quickstart-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        for directory in ["temp", "bin", "release", "empty"] {
            fs::create_dir_all(root.join(directory))?;
        }
        let root = long_path(&root)?;
        let fake = env!("CARGO_BIN_EXE_echo-setup-test-adb");
        fs::copy(fake, root.join("bin/adb.exe"))?;
        fs::copy(fake, root.join("release").join(SETUP))?;
        fs::write(root.join("release").join(ARCHIVE), archive()?)?;
        let fixture = Self(root);
        fixture.rehash()?;
        let script = include_str!("../../../scripts/quickstart.ps1").replace("@ECHO_VERSION@", "0.2.0");
        fs::write(fixture.0.join("quickstart.ps1"), script)?;
        fs::write(fixture.0.join("harness.ps1"), include_str!("quickstart/harness.ps1"))?;
        fs::write(fixture.0.join("codename"), "athena")?;
        fs::write(fixture.0.join(CONFIG), "synthetic config")?;
        fixture.replies(&json!({
            "devices": [devices(DEVICE)],
            "wifi-status": [wifi(&json!({"ok":true, "ssid":"Home", "reachable":true}))],
            "install": [{"out": "Echo 0.2.0 installed, linked and confirmed a fresh wake and played reply."}],
            "status": [{"out": json!({"type":"result", "command":"status", "ok":true,
                "versions":{"current":"0.2.0", "previous":null}, "process":"running", "process_user":"nobody",
                "uptime_seconds":5, "hassmic_link":"connected", "last_error":null}).to_string()}],
        }))?;
        Ok(fixture)
    }

    fn rehash(&self) -> Result {
        let mut sums = String::new();
        for name in [ARCHIVE, SETUP] {
            write!(
                sums,
                "{}  {name}\r\n",
                digest(&fs::read(self.0.join("release").join(name))?)
            )?;
        }
        Ok(fs::write(self.0.join("release/SHA256SUMS"), sums)?)
    }

    fn replies(&self, replies: &Value) -> Result {
        Ok(fs::write(self.0.join("replies.json"), replies.to_string())?)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }

    /// `path` puts the fake adb on PATH; otherwise only `-Adb` can find it. A piped run has no arguments, as with
    /// `irm|iex`, and takes its config from `ECHO_SETUP_CONFIG`.
    fn run(&self, shell: &str, pipe: bool, path: bool, args: &[&str], answers: &[&str]) -> Result<Output> {
        assert!(!pipe || args.is_empty(), "irm|iex passes no arguments");
        let mut command = Command::new(locate(shell)?);
        if pipe {
            command.env("ECHO_SETUP_CONFIG", self.0.join(CONFIG));
        } else {
            command.env_remove("ECHO_SETUP_CONFIG");
        }
        let output = command
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(self.0.join("harness.ps1"))
            .args(args)
            .env_remove("PSModulePath")
            .env_remove("ANDROID_HOME")
            .env_remove("ANDROID_SDK_ROOT")
            .env_remove("ECHO_SETUP_OPENAI_API_KEY_FILE")
            .env_remove("ECHO_SETUP_TEST_BOOTSTRAP")
            .env("PATH", self.0.join(if path { "bin" } else { "empty" }))
            .env("LOCALAPPDATA", self.0.join("empty"))
            .env("HOME", self.0.join("empty"))
            .env("TEMP", self.0.join("temp"))
            .env("TMP", self.0.join("temp"))
            .env("ECHO_SETUP_TEST_QUICKSTART", &self.0)
            .env("ECHO_SETUP_TEST_PIPE", if pipe { "1" } else { "0" })
            .env("ECHO_QUICKSTART_TEST_ANSWERS", serde_json::to_string(answers)?)
            .output()?;
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            !text.contains("SYNTHETIC"),
            "a device id or the password was printed: {text}"
        );
        assert!(!text.contains(&*self.0.to_string_lossy()), "local path printed: {text}");
        assert_eq!(
            fs::read_dir(self.0.join("temp"))?.count(),
            0,
            "private files left: {text}"
        );
        assert_eq!(text.contains("harness: the window stays open"), pipe, "{text}");
        Ok(output)
    }

    fn lines(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.0.join(name))
            .map_or_else(|_| Vec::new(), |text| text.lines().map(str::to_owned).collect())
    }

    fn calls(&self, role: &str) -> Result<Vec<Vec<String>>> {
        let mut calls = Vec::new();
        for line in self.lines("ledger") {
            let mut call: Vec<String> = serde_json::from_str(&line)?;
            if call.remove(0) == role {
                calls.push(call);
            }
        }
        Ok(calls)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The long form of a path: a runner's `TEMP` may be 8.3 (`RUNNER~1`), and PowerShell resolves
/// the paths it passes on to their long names.
fn long_path(path: &Path) -> Result<PathBuf> {
    let canonical = fs::canonicalize(path)?.to_string_lossy().into_owned();
    Ok(PathBuf::from(canonical.strip_prefix(r"\\?\").unwrap_or(&canonical)))
}

fn locate(shell: &str) -> Result<PathBuf> {
    let path = std::env::var_os("PATH").ok_or("PATH is unset")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join(shell))
        .find(|candidate| candidate.is_file())
        .ok_or_else(|| format!("{shell} is not on PATH").into())
}

/// A USTAR release archive like package-dist's: regular files, one name long enough to need the prefix field.
fn archive() -> Result<Vec<u8>> {
    let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for (name, data) in [
        ("MANIFEST", &b"synthetic manifest"[..]),
        ("bin/echo-bridge", &b"synthetic bridge"[..]),
        (LONG_MEMBER, &b"synthetic license"[..]),
    ] {
        let mut header = tar::Header::new_ustar();
        header.set_path(name)?;
        header.set_size(data.len().try_into()?);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append(&header, data)?;
    }
    Ok(builder.into_inner()?.finish()?)
}

fn code(output: &Output) -> Option<i32> {
    output.status.code()
}

#[test]
fn t3_quickstart_without_adb_names_platform_tools_and_runs_nothing() -> Result {
    for shell in SHELLS {
        let fixture = Fixture::new()?;
        let output = fixture.run(shell, false, false, &["-ReleaseDir", &fixture.path("release")], &[])?;
        assert_eq!(code(&output), Some(1));
        let stderr = String::from_utf8_lossy(&output.stderr);
        let url = "https://developer.android.com/tools/releases/platform-tools"; // lint-rules: allow-literal printed
        assert!(stderr.contains(url), "{stderr}");
        assert_eq!(fixture.lines("ledger"), Vec::<String>::new());
    }
    Ok(())
}

/// The first-install flow from an unpacked release: wait out zero and two devices, install, fail the sign-in
/// without Wi-Fi, join Wi-Fi over stdin, resume with the same options and report status.
#[test]
fn t3_quickstart_release_dir_joins_wifi_after_a_timed_out_install_and_resumes() -> Result {
    for shell in SHELLS {
        let fixture = Fixture::new()?;
        let timeout = "echo-setup: setup_chatgpt_timeout. ChatGPT sign-in did not complete before its deadline.";
        fixture.replies(&json!({
            "devices": [devices(""), devices("SYNTHETIC-A\tdevice\r\nSYNTHETIC-B\tdevice"), devices(DEVICE)],
            "wifi-status": [wifi(&json!({"ok":false, "error":"wifi-unsupported"})),
                            wifi(&json!({"ok":true, "ssid":null, "reachable":false}))],
            "wifi-join": [{"out": "Wi-Fi: Home (reachable)"}],
            "install": [{"err": timeout, "code": 3}, {"out": "Echo 0.2.0 installed."}],
            "status": [{"out": json!({"type":"result", "command":"status", "versions":{"current":"0.2.0"},
                "process":"running", "process_user":"nobody", "hassmic_link":"connected"}).to_string()}],
        }))?;
        let config = fixture.path(CONFIG);
        let args = ["-ReleaseDir", &fixture.path("release"), "-Config", &config];
        let output = fixture.run(shell, false, true, &args, &[SSID, PASSWORD, ""])?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            code(&output),
            Some(0),
            "{stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(stdout.contains("Found an Echo Show 8 (2nd gen) (athena)."), "{stdout}");
        assert!(
            stdout.contains("Echo 0.2.0 is running as nobody; the hassmic link is connected."),
            "{stdout}"
        );
        assert_eq!(fixture.lines("sleeps"), ["2", "2"]);
        let prompts = fixture.lines("prompts");
        assert_eq!(prompts.len(), 3);
        assert!(prompts[1].starts_with(&format!("Password for {SSID}")) && prompts[2].contains("resume"));
        assert_resumed_calls(&fixture, &config)?;
        let bundle = format!("{} {}", digest(b"synthetic manifest"), digest(b"synthetic bridge"));
        assert_eq!(fixture.lines("bundles"), [bundle.clone(), bundle]);
        assert_eq!(fixture.lines("stdin-digests"), [digest(PASSWORD.as_bytes())]);
        let model = ["-s", "SYNTHETIC-DEVICE", "shell", "getprop", "ro.product.device"];
        assert!(fixture.calls("adb")?.iter().any(|call| call == &model));
        assert_password_absent(&fixture.0, &output)?;
    }
    Ok(())
}

/// An Echo that was never on Wi-Fi: install stops with `setup_wifi_required` and leaves the Echo software running.
/// Wi-Fi status is retried while its listener starts, without real sleeps; then the operator joins from here, or
/// the Echo screen already joined, and the install resumes.
#[test]
fn t3_quickstart_retries_wifi_status_and_resumes_after_setup_wifi_required() -> Result {
    let wifi_required = "echo-setup: setup_wifi_required. The Echo cannot reach the internet.";
    let error = |code: &str| wifi(&json!({"ok":false, "error":code}));
    for shell in SHELLS {
        for on_screen in [false, true] {
            let fixture = Fixture::new()?;
            let settled = if on_screen {
                wifi(&json!({"ok":true, "ssid":"Home", "reachable":true}))
            } else {
                wifi(&json!({"ok":true, "ssid":null, "reachable":false}))
            };
            fixture.replies(&json!({
                "devices": [devices(DEVICE)],
                "wifi-status": [error("wifi-unsupported"), error("wifi-unavailable"), {"code": 1},
                                error("wifi-busy"), settled],
                "wifi-join": [{"out": "Wi-Fi: Home (reachable)"}],
                "install": [{"err": wifi_required, "code": 1}, {"out": "Echo 0.2.0 installed."}],
                "status": [{"out": "not json"}],
            }))?;
            let answers: &[&str] = if on_screen { &[""] } else { &[SSID, PASSWORD, ""] };
            let output = fixture.run(shell, false, true, &["-ReleaseDir", &fixture.path("release")], answers)?;
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert_eq!(
                code(&output),
                Some(0),
                "{stdout}{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(stdout.contains("sign in to ChatGPT on the Echo screen"), "{stdout}");
            assert_eq!(fixture.lines("sleeps"), ["3", "3", "3"], "only the Wi-Fi retries wait");
            assert_eq!(fixture.lines("prompts").len(), answers.len());
            assert!(
                fixture
                    .lines("prompts")
                    .last()
                    .is_some_and(|prompt| prompt.contains("resume"))
            );
            let operations: Vec<_> = fixture.calls("setup")?.iter().map(|call| call[..2].join(" ")).collect();
            let mut expected = vec!["wifi status", "install --from-dir"];
            expected.extend(["wifi status"; 4]);
            if !on_screen {
                expected.push("wifi join");
            }
            expected.extend(["install --from-dir", "status --json"]);
            assert_eq!(operations, expected);
            assert_eq!(stdout.contains("Wi-Fi: connected to Home."), on_screen, "{stdout}");
            assert_password_absent(&fixture.0, &output)?;
        }
    }
    Ok(())
}

/// Wi-Fi status, install, Wi-Fi status, join, the same install again, status.
fn assert_resumed_calls(fixture: &Fixture, config: &str) -> Result {
    let adb = fixture.path("bin\\adb.exe");
    let calls = fixture.calls("setup")?;
    let operations: Vec<_> = calls.iter().map(|call| call[..2].join(" ")).collect();
    assert_eq!(operations[..3], ["wifi status", "install --from-dir", "wifi status"]);
    assert_eq!(operations[3..], ["wifi join", "install --from-dir", "status --json"]);
    assert_eq!(calls[3], ["wifi", "join", "--ssid", SSID, "--adb", &adb]);
    assert_eq!(calls[1], calls[4], "the resume repeats the same options");
    assert_eq!(calls[1][3..], ["--config", config, "--adb", &adb]);
    assert!(Path::new(&calls[1][2]).starts_with(fixture.0.join("temp")));
    Ok(())
}

fn assert_password_absent(root: &Path, output: &Output) -> Result {
    let utf16: Vec<u8> = PASSWORD.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let needles = [PASSWORD.as_bytes(), &utf16[..]];
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory)? {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let bytes = fs::read(&path)?;
                for needle in needles {
                    assert!(
                        !bytes.windows(needle.len()).any(|w| w == needle),
                        "password in {}",
                        path.display()
                    );
                }
            }
        }
    }
    for stream in [&output.stdout, &output.stderr] {
        assert!(!stream.windows(PASSWORD.len()).any(|w| w == PASSWORD.as_bytes()));
    }
    Ok(())
}

/// The paired version downloads and verifies echo-setup: from a file run with -Version, -Adb and -Serial, and
/// under `irm|iex` with no arguments, the stamped version and `ECHO_SETUP_CONFIG`.
#[test]
fn t3_quickstart_version_download_with_wifi_connected_asks_nothing() -> Result {
    for shell in SHELLS {
        for pipe in [false, true] {
            let fixture = Fixture::new()?;
            let pair = if pipe {
                DEVICE
            } else {
                "SYNTHETIC-A\tdevice\r\nSYNTHETIC-B\tdevice"
            };
            fixture.replies(&json!({
                "devices": [devices(pair)],
                "wifi-status": [wifi(&json!({"ok":true, "ssid":"Home", "reachable":true}))],
                "install": [{"out": "Echo 0.2.0 installed."}],
                "status": [{"out": "not json"}],
            }))?;
            let adb = fixture.path("bin\\adb.exe");
            let args = ["-Version", "v0.2.0", "-Adb", &adb, "-Serial", "SYNTHETIC-B"];
            let output = fixture.run(shell, pipe, pipe, if pipe { &[] } else { &args }, &[])?;
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(code(&output), Some(0), "{stdout}{stderr}");
            assert!(stdout.contains("Wi-Fi: connected to Home."), "{stdout}");
            assert!(stdout.contains("its status could not be read"), "{stdout}");
            let requests = fixture.lines("requests");
            assert_eq!(requests.len(), 2);
            assert!(requests[0].starts_with("https://") && requests[0].ends_with(&format!("/v0.2.0/{SETUP}")));
            assert!(requests[1].ends_with("/v0.2.0/SHA256SUMS"));
            let calls = fixture.calls("setup")?;
            let config = fixture.path(CONFIG);
            let tail = if pipe {
                vec!["--config", &config, "--adb", &adb]
            } else {
                vec!["--adb", &adb, "--serial", "SYNTHETIC-B"]
            };
            assert_eq!(calls[1], [&["install", "--version", "0.2.0"][..], &tail].concat());
            assert_eq!(calls.len(), 3);
            assert!(fixture.lines("prompts").is_empty() && fixture.lines("sleeps").is_empty());
        }
    }
    Ok(())
}

#[test]
fn t3_quickstart_refusals_stop_before_install() -> Result {
    for shell in SHELLS {
        for case in ["crown", "archive", "setup", "usage", "root"] {
            let fixture = Fixture::new()?;
            let release = fixture.path("release");
            let mut args = vec!["-ReleaseDir", &release];
            let (expected, message) = match case {
                "crown" => {
                    fs::write(fixture.0.join("codename"), "crown")?;
                    (1, "this device is 'crown'. Echo installs only on athena")
                }
                "archive" | "setup" => {
                    let name = if case == "archive" { ARCHIVE } else { SETUP };
                    let mut bytes = fs::read(fixture.0.join("release").join(name))?;
                    bytes.push(0);
                    fs::write(fixture.0.join("release").join(name), bytes)?;
                    (1, "does not match SHA256SUMS (checksum mismatch)")
                }
                "usage" => {
                    args.extend(["-Password", "x"]);
                    (2, "invalid usage")
                }
                _ => {
                    let refusal = "echo-setup: a2_root_required. Select a rooted Echo Show 8 or 5 (2nd gen).";
                    fixture.replies(&json!({
                        "devices": [devices(DEVICE)],
                        "wifi-status": [wifi(&json!({"ok":true, "ssid":"Home", "reachable":true}))],
                        "install": [{"err": refusal, "code": 1}],
                    }))?;
                    (1, "a2_root_required")
                }
            };
            let output = fixture.run(shell, false, true, &args, &[])?;
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(code(&output), Some(expected), "{case}: {stderr}");
            assert!(stderr.contains(message), "{case}: {stderr}");
            let installs = fixture
                .calls("setup")?
                .iter()
                .filter(|call| call[0] == "install")
                .count();
            assert_eq!(installs, usize::from(case == "root"), "{case}");
            assert!(fixture.lines("prompts").is_empty(), "{case}");
            assert_eq!(fixture.lines("ledger").is_empty(), case == "usage", "{case}");
        }
    }
    Ok(())
}

/// The quickstart's model list is the installer's: athena and cronos.
#[test]
fn t3_quickstart_models_match_the_installer_gate() {
    let gate = include_str!("../../echo-bridge-install/src/install/android/model.rs");
    let script = include_str!("../../../scripts/quickstart.ps1");
    let table = gate
        .split("const SUPPORTED")
        .nth(1)
        .and_then(|rest| rest.split("];").next())
        .unwrap_or("");
    let mut models: Vec<&str> = table
        .split('"')
        .skip(1)
        .step_by(2)
        .filter(|value| value.bytes().all(|c| c.is_ascii_lowercase()))
        .collect();
    models.dedup();
    assert_eq!(models, ["athena", "cronos"]);
    let line = script
        .lines()
        .find(|line| line.starts_with("$EchoModels = "))
        .unwrap_or("");
    let listed: Vec<&str> = line
        .split("; ")
        .map(|entry| entry.trim_start_matches("$EchoModels = [ordered]@{ "))
        .collect();
    assert_eq!(
        listed
            .iter()
            .map(|entry| entry.split(' ').next().unwrap_or(""))
            .collect::<Vec<_>>(),
        models
    );
}

/// The download is the paired bootstrap's own: one function, byte for byte.
#[test]
fn t3_quickstart_shares_the_bootstraps_download() {
    let function = |source: &'static str| {
        source
            .split("function Get-EchoReleaseFile")
            .nth(1)
            .and_then(|rest| rest.split("\n}\n").next())
            .unwrap_or("missing")
    };
    let bootstrap = function(include_str!("../../../scripts/install.ps1"));
    assert_ne!(bootstrap, "missing");
    assert_eq!(function(include_str!("../../../scripts/quickstart.ps1")), bootstrap);
}
