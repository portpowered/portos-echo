//! T3 public CLI with the streamed legacy adapter, a real fixture tree and fake adb.
use super::*;
use crate::codex_tmp::{self, TMP};
use std::{
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};

const BASE: &str = "data/local/echo-bridge/private";
const DISPOSABLE: [(&str, &[u8]); 9] = [
    ("codex-home/.tmp/stale", b"temp"),
    ("codex-home/cache/remote_plugin_catalog/index", b"catalog"),
    ("codex-home/logs_2.sqlite", b"db"),
    ("codex-home/logs_2.sqlite-wal", b"wal"),
    ("codex-home/logs_2.sqlite-shm", b"shm"),
    ("bridge.log.1", b"log"),
    ("bridge.log.2", b"log2"),
    ("bridge.trace.1", b"trace"),
    ("bridge.trace.2", b"trace2"),
];
const KEPT: [(&str, &[u8]); 7] = [
    ("bridge.toml", b"synthetic config"),
    ("codex-home/auth.json", b"synthetic credential"),
    ("credentials/logs_2.sqlite", b"synthetic credential lookalike"),
    ("portos/grant.json", b"synthetic grant"),
    ("screen-pairing.txt", b"synthetic pairing"),
    ("bridge.log", b"active log"),
    ("bridge.trace", b"active trace"),
];
const TOTALS: &str = "Reclaimed caches: bridge.trace rotations 11 bytes, codex-home/logs_*.sqlite 8 bytes, codex-home/cache 7 bytes, bridge.log rotations 7 bytes, codex-home/.tmp 4 bytes.";
const FREE: &str = "sh -s -- --device install-free";
const RECLAIM: &str = "sh -s -- --device reclaim-caches";
const CAPACITY: &str = "sh -s -- --device install-capacity legacy";

fn write(path: &Path, bytes: &[u8]) -> Result {
    fs::create_dir_all(path.parent().ok_or("fixture parent")?)?;
    fs::write(path, bytes)?;
    Ok(())
}

fn executable(path: &Path, source: &str) -> Result {
    write(path, source.as_bytes())?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

fn fixture(populated: bool) -> Result<Fixture> {
    let fixture = Fixture::new()?;
    let root = &fixture.0;
    executable(&root.join("data/local/hassmic/runas"), "#!/bin/sh\nexit 1\n")?;
    executable(
        &root.join("df"),
        r#"#!/bin/sh
printf 'header\ndata 2000000 0 %s 0%% /data\n' "${ECHO_SETUP_TEST_FREE_KIB:?}"
"#,
    )?;
    executable(
        &root.join("ps"),
        r#"#!/bin/sh
set -eu
root=$ECHO_SETUP_TEST_ROOT
printf 'PID NAME\n'
if [ -e "$root/stubborn" ]; then
  printf '1 echo-bridge\n'
elif [ -e "$root/bridge-live" ]; then
  if [ -f "$root/data/local/echo-bridge/private/run/finished" ]; then
    /bin/rm "$root/bridge-live"
    printf 'park acknowledged\n' > "$root/verified-stop"
  else
    printf '1 echo-bridge\n'
  fi
fi
"#,
    )?;
    executable(
        &root.join("rm"),
        r#"#!/bin/sh
set -eu
root=$ECHO_SETUP_TEST_ROOT
if [ "$1" = -- ]; then
  test -d "$root/data/local/echo-bridge.lock"
  test ! -e "$root/bridge-live"
  case $2 in */cache/*) test ! -e "$root/deny-cache-unlink" ;; esac
  /bin/rm "$@"
  printf 'unlink\n' >> "$root/reclaimed-files"
else
  exec /bin/rm "$@"
fi
"#,
    )?;
    fs::write(root.join("free-kib"), "348160")?;
    fs::write(root.join("after-free-kib"), "1363148")?;
    let private = root.join(BASE);
    for (leaf, value) in KEPT {
        write(&private.join(leaf), value)?;
    }
    if populated {
        for (leaf, value) in DISPOSABLE {
            write(&private.join(leaf), value)?;
        }
    }
    Ok(fixture)
}

fn install(fixture: &Fixture) -> Result<Output> {
    Ok(fixture
        .install()
        .args(["--reclaim-caches", "--from-dir"])
        .arg(fixture.bundle()?)
        .output()?)
}

fn files(root: &Path) -> Result<BTreeMap<PathBuf, Vec<u8>>> {
    fn collect(path: &Path, root: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) -> Result {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                collect(&path, root, files)?;
            } else {
                files.insert(path.strip_prefix(root)?.to_path_buf(), fs::read(&path)?);
            }
        }
        Ok(())
    }
    let mut files = BTreeMap::new();
    collect(root, root, &mut files)?;
    Ok(files)
}

fn message(output: &Output, expected: &str) -> Result {
    let expected = serde_json::json!({"type":"instruction","message":expected});
    let matches = String::from_utf8(output.stdout.clone())?
        .lines()
        .map(serde_json::from_str::<serde_json::Value>)
        .filter(|line| line.as_ref().is_ok_and(|value| *value == expected))
        .count();
    assert_eq!(
        matches,
        1,
        "expected {expected}; stdout={}",
        String::from_utf8_lossy(&output.stdout)
    );
    Ok(())
}

fn commands(fixture: &Fixture) -> Result<Vec<String>> {
    Ok(fixture
        .ledger()?
        .into_iter()
        .filter_map(|mut args| args.pop())
        .collect())
}

fn contains_stage(commands: &[String]) -> bool {
    commands.iter().any(|command| command.contains("/echo-setup-"))
}

#[test]
fn t3_install_reclaim_caches_unlinks_codex_tmp_aliases_only_after_stop() -> Result {
    let fixture = fixture(false)?;
    let private = fixture.0.join(BASE);
    let before = files(&private)?;
    codex_tmp::seed_tmp(&private, true)?;
    symlink(private.join("codex-home/auth.json"), private.join(TMP).join("outside"))?;
    fs::create_dir_all(private.join("run/control"))?;
    fs::write(fixture.0.join("bridge-live"), b"")?;
    let output = install(&fixture)?;
    assert_eq!(output.status.code(), Some(0), "{}", private_output(&output)?);
    message(&output, "Reclaimed caches: codex-home/.tmp 11 bytes.")?;
    assert!(fs::symlink_metadata(private.join(TMP)).is_err());
    assert_eq!(files(&private)?, before);
    assert_eq!(
        fs::read_to_string(fixture.0.join("reclaimed-files"))?,
        "unlink\n".repeat(5)
    );
    assert_eq!(fs::read(fixture.0.join("verified-stop"))?, b"park acknowledged\n");
    let commands = commands(&fixture)?;
    assert_eq!(&commands[3..6], [FREE, RECLAIM, CAPACITY]);
    assert!(!contains_stage(&commands[..6]));
    assert!(contains_stage(&commands[6..]));
    writeln!(
        io::stdout(),
        "fork tmp: verified stop, 4 links and 1 file removed, 11 bytes; retained files match, rechecked before staging"
    )?;
    Ok(())
}

#[test]
fn t3_install_reclaim_caches_refuses_tmp_root_link_before_unlink() -> Result {
    let fixture = fixture(true)?;
    let private = fixture.0.join(BASE);
    let sentinel = fixture.0.join("retained-dir");
    write(&sentinel.join("sentinel"), b"outside sentinel")?;
    let link = private.join(TMP);
    symlink(&sentinel, &link)?;
    let earlier = private.join("codex-home/.tmp/stale");
    let output = install(&fixture)?;
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(private_output(&output)?["error"], "reclaim_failed");
    assert_eq!(fs::read(&earlier)?, b"temp");
    assert_eq!(fs::read(sentinel.join("sentinel"))?, b"outside sentinel");
    assert_eq!(fs::read_link(link)?, sentinel);
    assert!(!fixture.0.join("reclaimed-files").exists());
    assert_eq!(&commands(&fixture)?[3..], [FREE, RECLAIM]);
    writeln!(
        io::stdout(),
        "fork tmp root link: reclaim_failed, 0 unlinks/stages, earlier cache and sentinel match"
    )?;
    Ok(())
}

#[test]
fn t3_install_reclaim_caches_removes_only_the_policy_after_verified_stop() -> Result {
    let fixture = fixture(true)?;
    let private = fixture.0.join(BASE);
    let mut before = files(&private)?;
    fs::create_dir_all(private.join("run/control"))?;
    fs::write(fixture.0.join("bridge-live"), b"")?;
    let output = install(&fixture)?;
    let result = private_output(&output)?;
    assert_eq!(output.status.code(), Some(0), "{result}");
    message(&output, TOTALS)?;
    let removed: Vec<_> = DISPOSABLE
        .iter()
        .map(|(leaf, _)| before.remove(Path::new(leaf)))
        .collect();
    assert_eq!(removed, DISPOSABLE.map(|(_, bytes)| Some(bytes.to_vec())));
    assert_eq!(files(&private)?, before);
    assert!(!private.join("codex-home/.tmp").exists() && !private.join("codex-home/cache").exists());
    assert_eq!(
        fs::read_to_string(fixture.0.join("verified-stop"))?,
        "park acknowledged\n"
    );
    assert_eq!(
        fs::read_to_string(fixture.0.join("reclaimed-files"))?,
        "unlink\n".repeat(9)
    );
    let commands = commands(&fixture)?;
    assert_eq!(&commands[3..6], [FREE, RECLAIM, CAPACITY]);
    assert!(!contains_stage(&commands[..6]));
    assert!(contains_stage(&commands[6..]));
    writeln!(
        io::stdout(),
        "F08: verified stop; 9 exact removals, 37 bytes; 7 files byte-identical; rechecked before stage"
    )?;
    Ok(())
}

#[test]
fn t3_install_reclaim_caches_refuses_failed_stop_links_and_wrong_kinds() -> Result {
    for fault in ["stop", "link", "kind", "hardlink"] {
        let fixture = fixture(true)?;
        let private = fixture.0.join(BASE);
        let outside = fixture.0.join("outside");
        fs::write(&outside, b"outside sentinel")?;
        let expected = match fault {
            "stop" => {
                fs::write(fixture.0.join("stubborn"), b"")?;
                "stop_failed"
            }
            "link" => {
                symlink(&outside, private.join("codex-home/cache/linked"))?;
                "reclaim_failed"
            }
            "kind" => {
                fs::create_dir(private.join("codex-home/logs_other.sqlite"))?;
                "reclaim_failed"
            }
            _ => {
                fs::hard_link(&outside, private.join("bridge.trace.1.link"))?;
                fs::rename(private.join("bridge.trace.1.link"), private.join("bridge.trace.1"))?;
                "reclaim_failed"
            }
        };
        let before = files(&private)?;
        let output = install(&fixture)?;
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(private_output(&output)?["error"], expected);
        assert_eq!(files(&private)?, before);
        assert_eq!(fs::read(&outside)?, b"outside sentinel");
        assert_eq!(&commands(&fixture)?[3..], [FREE, RECLAIM]);
    }
    writeln!(
        io::stdout(),
        "F09: failed stop, symlink, wrong type and hard link refused; 0 removals and stages"
    )?;
    Ok(())
}

#[test]
fn t3_install_reclaim_caches_empty_stopped_fixture_reports_zero() -> Result {
    let fixture = fixture(false)?;
    let before = files(&fixture.0.join(BASE))?;
    let output = install(&fixture)?;
    let result = private_output(&output)?;
    assert_eq!(output.status.code(), Some(0), "{result}");
    message(&output, "Reclaimed caches: 0 bytes.")?;
    assert_eq!(files(&fixture.0.join(BASE))?, before);
    assert_eq!(&commands(&fixture)?[3..6], [FREE, RECLAIM, CAPACITY]);
    writeln!(
        io::stdout(),
        "F10: already stopped, 0 bytes removed, unchanged file set, rechecked before stage"
    )?;
    Ok(())
}

#[test]
fn t3_install_reclaim_caches_rechecks_and_refuses_a_still_short_device() -> Result {
    let fixture = fixture(true)?;
    fs::write(fixture.0.join("after-free-kib"), "32768")?;
    let output = install(&fixture)?;
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(private_output(&output)?["error"], "insufficient_device_space");
    message(&output, TOTALS)?;
    message(&output, "Install needs 65 MiB on /data; 32 MiB available.")?;
    assert_eq!(
        files(&fixture.0.join(BASE))?,
        BTreeMap::from(KEPT.map(|(leaf, bytes)| (leaf.into(), bytes.to_vec())))
    );
    assert_eq!(&commands(&fixture)?[3..], [FREE, RECLAIM, CAPACITY]);
    writeln!(
        io::stdout(),
        "F11: 37 bytes removed, refreshed 65 MiB required and 32 MiB available, 0 stages"
    )?;
    Ok(())
}

#[test]
fn t3_install_reclaim_caches_historical_a2_refuses_before_stop() -> Result {
    let fixture = fixture(true)?;
    let active = fixture.0.join("data/local/echo/private");
    write(&active.join("codex-home/cache/stale"), b"unchanged")?;
    fs::write(fixture.0.join("a2-installed"), "0.2.0\n")?;
    let before = files(&active)?;
    let output = install(&fixture)?;
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(private_output(&output)?["error"], "reclaim_failed");
    assert_eq!(files(&active)?, before);
    let commands = commands(&fixture)?;
    assert_eq!(commands[commands.len() - 2], FREE);
    assert!(
        commands
            .last()
            .is_some_and(|command| command.ends_with("install --host reclaim-caches"))
    );
    assert!(commands.iter().all(|command| !command.contains("--host stop")));
    assert!(!contains_stage(&commands));
    writeln!(
        io::stdout(),
        "F12 historical: unsupported private operation refused before stop, 0 removals and stages"
    )?;
    Ok(())
}

#[test]
fn t3_install_reclaim_caches_partial_failure_reports_removed_bytes_and_retries() -> Result {
    let fixture = fixture(true)?;
    let private = fixture.0.join(BASE);
    let mut before = files(&private)?;
    fs::write(fixture.0.join("deny-cache-unlink"), b"")?;
    let output = install(&fixture)?;
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(private_output(&output)?["error"], "reclaim_failed");
    message(&output, "Reclaimed caches: codex-home/.tmp 4 bytes.")?;
    assert_eq!(
        before.remove(Path::new("codex-home/.tmp/stale")),
        Some(b"temp".to_vec())
    );
    assert_eq!(files(&private)?, before);
    assert_eq!(&commands(&fixture)?[3..], [FREE, RECLAIM]);
    fs::remove_file(fixture.0.join("deny-cache-unlink"))?;
    fs::remove_file(fixture.0.join("ledger"))?;
    let output = install(&fixture)?;
    let result = private_output(&output)?;
    assert_eq!(output.status.code(), Some(0), "{result}");
    message(
        &output,
        "Reclaimed caches: bridge.trace rotations 11 bytes, codex-home/logs_*.sqlite 8 bytes, codex-home/cache 7 bytes, bridge.log rotations 7 bytes.",
    )?;
    assert_eq!(
        files(&private)?,
        BTreeMap::from(KEPT.map(|(leaf, bytes)| (leaf.into(), bytes.to_vec())))
    );
    assert_eq!(&commands(&fixture)?[3..6], [FREE, RECLAIM, CAPACITY]);
    writeln!(
        io::stdout(),
        "F13: failure reported 4 removed bytes and 0 stages; retry removed only remaining 33 bytes"
    )?;
    Ok(())
}

#[test]
fn t3_install_reclaim_caches_help_and_install_only_usage() -> Result {
    let fixture = Fixture::without_setup()?;
    let output = fixture.command().args(["install", "--help"]).output()?;
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8(output.stdout)?.lines().any(|line| {
        line == "--reclaim-caches removes regenerable caches after a verified bridge stop and rechecks /data."
    }));
    for args in [
        ["update", "--reclaim-caches", "--json"],
        ["install", "--reclaim-caches", "--reclaim-caches"],
        ["install", "--reclaim-caches", "true"],
    ] {
        let output = fixture
            .command()
            .args(args)
            .args(["--adb", env!("CARGO_BIN_EXE_echo-setup-test-adb"), "--from-dir"])
            .arg(fixture.bundle()?)
            .output()?;
        assert_eq!(output.status.code(), Some(2));
    }
    assert_eq!(fixture.ledger()?.len(), 0);
    writeln!(
        io::stdout(),
        "F14: install help documents verified stop, three invalid uses exit 2, 0 adb calls"
    )?;
    Ok(())
}
