//! T3: the real installer CLI sees controlled adb capacity replies.
use super::*;
use std::path::Path;

const MIB: u64 = 1024 * 1024;
const SHORT: &str = "Install needs 940 MiB on /data; 340 MiB available.";
const CLASSES: &str = "Regenerable space: codex-home/cache 175 MiB, codex-home/logs_*.sqlite (including sidecars) 84 MiB, codex-home/.tmp 80 MiB.";
const FIX: &str = "Free space on /data and run install again.";

fn capacity(kib: u64, carried: u64, disposable: bool) -> String {
    let [tmp, cache, logs] = if disposable {
        [80 * MIB, 175 * MIB, 84 * MIB]
    } else {
        [0; 3]
    };
    let filtered = carried - tmp - cache - logs;
    format!(
        "disk_free_kib={kib}\ncarry_present_bytes={carried}\ncarry_filtered_bytes={filtered}\ncodex-home/.tmp_bytes={tmp}\ncodex-home/cache_bytes={cache}\ncodex-home/logs_*.sqlite_bytes={logs}\nbridge.log_rotations_bytes=0\nbridge.trace_rotations_bytes=0\n"
    )
}

fn native(bundle: &Path) -> Result {
    let path = bundle.join("MANIFEST");
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    let files = manifest["files"].as_object_mut().ok_or("invalid fixture manifest")?;
    for name in REQUIRED
        .iter()
        .copied()
        .filter(|name| name.starts_with("apk/") || name.starts_with("scripts/"))
    {
        fs::remove_file(bundle.join(name))?;
        files.remove(name);
    }
    manifest["format"] = 2.into();
    manifest["components"] = serde_json::json!({"echo_screen": {"sha256": digest(b"synthetic APK")}});
    fs::write(path, serde_json::to_vec(&manifest)?)?;
    Ok(())
}

fn assert_read_only(fixture: &Fixture, a2: bool) -> Result {
    let calls = fixture.ledger()?;
    let [devices, owner, model, prerequisite, probe] = calls.as_slice() else {
        return Err(format!("expected five read operations, got {calls:?}").into());
    };
    assert_eq!(devices, &["devices"]);
    assert_eq!(model[3], "getprop ro.product.device 2>/dev/null || true");
    for call in [owner, model, prerequisite, probe] {
        assert_eq!(call[..3], ["-s", "SYNTHETIC-DEVICE", "shell"]);
        assert_eq!(call.len(), 4);
    }
    assert!(owner[3].starts_with("for p in /data/local/echo/bin/.install "));
    let (prerequisite_expected, probe_expected) = if a2 {
        ("id -ru && id -u", "sh -s -- --device install-capacity a2")
    } else {
        (
            "test -x /data/local/hassmic/runas",
            "sh -s -- --device install-capacity legacy",
        )
    };
    assert_eq!(prerequisite[3], prerequisite_expected);
    assert_eq!(probe[3], probe_expected);
    assert!(!fixture.0.join("adapter-input").exists());
    Ok(())
}

#[test]
fn t3_install_disk_preflight_refuses_short_space_on_both_routes_without_writes() -> Result {
    for a2 in [false, true] {
        for json in [false, true] {
            let fixture = Fixture::without_setup()?;
            let bundle = fixture.bundle()?;
            if a2 {
                native(&bundle)?;
            }
            // Verified fixture members total less than one MiB after copying.
            fs::write(fixture.0.join("capacity"), capacity(340 * 1024, 875 * MIB, true))?;
            let mut command = fixture.command();
            command
                .args([
                    "install",
                    "--adb",
                    env!("CARGO_BIN_EXE_echo-setup-test-adb"),
                    "--from-dir",
                ])
                .arg(bundle)
                .env("HTTPS_PROXY", "http://127.0.0.1:1")
                .env("NO_PROXY", "");
            if json {
                command.arg("--json");
            }
            let output = command.output()?;
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            assert_refusal(output, json)?;
            assert_read_only(&fixture, a2)?;
        }
    }
    Ok(())
}

#[test]
fn t3_install_disk_preflight_reserves_full_state_for_unmarked_native_bundle() -> Result {
    use std::io::Write as _;
    let fixture = Fixture::without_setup()?;
    let bundle = fixture.bundle()?;
    native(&bundle)?;
    fs::write(fixture.0.join("capacity"), capacity(700 * 1024, 875 * MIB, true))?;
    let output = fixture
        .command()
        .args([
            "install",
            "--adb",
            env!("CARGO_BIN_EXE_echo-setup-test-adb"),
            "--from-dir",
        ])
        .arg(bundle)
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("NO_PROXY", "")
        .output()?;
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(output.stdout)?,
        format!("Install needs 940 MiB on /data; 700 MiB available.\n{CLASSES}\n")
    );
    assert_eq!(
        String::from_utf8(output.stderr)?,
        format!("echo-setup: insufficient_device_space. {FIX}\n")
    );
    assert_read_only(&fixture, true)?;
    writeln!(
        std::io::stdout(),
        "F06: historical format 2, required=940 MiB, available=700 MiB, device writes=0"
    )?;
    Ok(())
}

fn assert_refusal(output: Output, json: bool) -> Result {
    if json {
        let result = private_output(&output)?;
        assert_eq!(
            result,
            serde_json::json!({
                "type":"result", "command":"install", "ok":false, "error":"insufficient_device_space", "fix":FIX,
            })
        );
        let raw = String::from_utf8(output.stdout)?;
        let mut messages = raw.lines();
        for expected in [SHORT, CLASSES] {
            let instruction: serde_json::Value = serde_json::from_str(messages.next().ok_or("missing instruction")?)?;
            assert_eq!(
                instruction,
                serde_json::json!({"type":"instruction","message":expected})
            );
        }
        assert_eq!(messages.count(), 1);
    } else {
        assert_eq!(String::from_utf8(output.stdout)?, format!("{SHORT}\n{CLASSES}\n"));
        assert_eq!(
            String::from_utf8(output.stderr)?,
            format!("echo-setup: insufficient_device_space. {FIX}\n")
        );
    }
    Ok(())
}

#[test]
fn t3_install_disk_preflight_exact_legacy_budget_continues_to_install() -> Result {
    let fixture = Fixture::new()?;
    let bundle = fixture.bundle()?;
    let private = fixture.0.join("retained-private");
    fs::write(&private, b"synthetic retained config")?;
    let members = fs::metadata(bundle.join("MANIFEST"))?.len();
    let file = fs::metadata(bundle.join("bin/echo-bridge"))?.len();
    // 17 staged members and 10 published members, plus their respective manifest copies.
    let release = file * (17 + 10) + members * 2;
    assert!(release < 8 * 1024);
    fs::write(
        fixture.0.join("capacity"),
        capacity(64 * 1024 + 8, 8 * 1024 - release, false),
    )?;
    let output = fixture.install().arg("--from-dir").arg(bundle).output()?;
    let result = private_output(&output)?;
    assert_eq!(output.status.code(), Some(0), "{result}");
    assert_eq!(result["setup"], "complete");
    assert_eq!(fs::read(private)?, b"synthetic retained config");
    let calls = fixture.ledger()?;
    assert_eq!(calls[4][3], "sh -s -- --device install-capacity legacy");
    assert_eq!(calls[5][3], "sh -s -- --device stop");
    assert!(
        calls
            .iter()
            .any(|call| call.get(3).is_some_and(|arg| arg.contains("--device install --bundle")))
    );
    Ok(())
}

#[test]
fn t3_install_disk_preflight_rejects_failed_and_invalid_reads_without_writes() -> Result {
    for reply in [None, Some("disk_free_kib=999999999\nSYNTHETIC-PRIVATE-PATH=1\n")] {
        let fixture = Fixture::without_setup()?;
        let bundle = fixture.bundle()?;
        if let Some(reply) = reply {
            fs::write(fixture.0.join("capacity"), reply)?;
        } else {
            fs::write(fixture.0.join("capacity-failed"), b"")?;
        }
        let output = fixture.install().arg("--from-dir").arg(bundle).output()?;
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(private_output(&output)?["error"], "device_space_unverified");
        assert_read_only(&fixture, false)?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn t3_install_disk_preflight_cancellation_interrupts_read_without_writes() -> Result {
    use tokio::io::AsyncReadExt as _;
    let fixture = Fixture::without_setup()?;
    let bundle = fixture.bundle()?;
    let barrier = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    fs::write(
        fixture.0.join("capacity-barrier"),
        barrier.local_addr()?.port().to_string(),
    )?;
    let mut command = fixture.install();
    command
        .arg("--from-dir")
        .arg(bundle)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let child = tokio::process::Command::from(command).kill_on_drop(true).spawn()?;
    let (mut stream, _) = tokio::time::timeout(std::time::Duration::from_secs(5), barrier.accept()).await??;
    let mut ready = [0; 5];
    stream.read_exact(&mut ready).await?;
    assert_eq!(&ready, b"ready");
    assert!(
        Command::new("kill")
            .args(["-INT", &child.id().ok_or("missing CLI child")?.to_string()])
            .status()?
            .success()
    );
    let output = child.wait_with_output().await?;
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(private_output(&output)?["error"], "setup_cancelled");
    assert_read_only(&fixture, false)
}

#[cfg(target_os = "linux")]
#[test]
fn t3_install_disk_preflight_device_probe_sizes_the_real_fixture_tree() -> Result {
    use std::os::unix::fs::PermissionsExt as _;
    let fixture = Fixture::without_setup()?;
    for (name, length) in [
        ("private/codex-home/.tmp/partial", 3),
        ("private/codex-home/cache/child", 5),
        ("private/codex-home/logs_2.sqlite", 7),
        ("private/codex-home/logs_2.sqlite-wal", 11),
        ("private/codex-home/logs_2.sqlite-shm", 13),
        ("private/bridge.log.1", 17),
        ("private/bridge.trace.2", 19),
        ("private/bridge.toml", 23),
        ("private/bridge.trace", 29),
        ("private/bridge.log", 31),
        ("private/credentials/logs_2.sqlite", 32),
        ("private/codex-home/logs_nested/retained.sqlite", 2),
        ("home/settings.toml", 37),
        ("bin/previous", 41),
        ("MANIFEST", 43),
    ] {
        let file = fixture.0.join("echo-bridge").join(name);
        fs::create_dir_all(file.parent().ok_or("missing parent")?)?;
        fs::File::create(file)?.set_len(length)?;
    }
    let df = fixture.0.join("df");
    fs::write(
        &df,
        "#!/bin/sh\ntest \"$1 $2\" = '-k /data/local' || exit 1\nprintf 'header\\ndata 1000 100 777 10%% /data\\n'\n",
    )?;
    fs::set_permissions(&df, fs::Permissions::from_mode(0o700))?;
    assert_device_probe(&fixture, "legacy", 84, 84, 5)?;
    assert_device_probe(&fixture, "a2", 200, 125, 5)?;
    fs::create_dir_all(fixture.0.join("echo/private"))?;
    assert_device_probe(&fixture, "a2", 37, 37, 5)?;
    fs::remove_dir(fixture.0.join("echo/private"))?;

    let stat = fixture.0.join("stat");
    fs::write(
        &stat,
        r#"#!/bin/sh
/usr/bin/stat "$@" || exit 1
for entry do
  case $entry in
    */codex-home/cache/child)
      if [ ! -e "$entry.grew" ]; then
        printf '0123456789' >> "$entry" || exit 1
        touch "$entry.grew" || exit 1
      fi
      ;;
  esac
done
"#,
    )?;
    fs::set_permissions(&stat, fs::Permissions::from_mode(0o700))?;
    assert_device_probe(&fixture, "a2", 200, 125, 15)?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn assert_device_probe(fixture: &Fixture, route: &str, carried: u64, filtered: u64, cache: u64) -> Result {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/echo-install-setup.sh");
    let output = Command::new("sh")
        .env("PATH", crate::codex_tmp::no_awk::path(&fixture.0, false)?)
        .args(["-ec", ". \"$1\"; setup_install_capacity \"$2\" \"$3\"", "sh"])
        .arg(script)
        .arg(&fixture.0)
        .arg(route)
        .output()?;
    crate::codex_tmp::no_awk::assert_unused(&fixture.0);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout)?,
        format!(
            "disk_free_kib=777\ncarry_present_bytes={carried}\ncarry_filtered_bytes={filtered}\ncodex-home/.tmp_bytes=3\ncodex-home/cache_bytes={cache}\ncodex-home/logs_*.sqlite_bytes=31\nbridge.log_rotations_bytes=17\nbridge.trace_rotations_bytes=19\n"
        )
    );
    Ok(())
}

#[cfg(target_os = "linux")]
#[path = "tmp_journeys.rs"]
mod tmp_journeys;
