//! T3 witness for the installer-authored projection, run by the host's sh.
use super::*;
use std::os::unix::fs::{MetadataExt, PermissionsExt};

const SCRIPT: &str = include_str!("../../src/setup/confirmation/trace.sh");
const HISTORY: &str = "{\"event\":\"reply.played\",\"outcome\":\"played\",\"run_id\":\"run-8\"}\n";
const FRESH: &str = concat!(
    "{\"elapsed_ms\":10,\"event\":\"wyoming.run_started\",\"provider_auth_mode\":\"chatgpt\",\"run_id\":\"run-9\"}\n",
    "{\"event\":\"other\",\"private\":{\"event\":\"reply.played\",\"outcome\":\"played\",\"run_id\":\"run-9\"},",
    "\"text\":\"SYNTHETIC-PRIVATE \\\"event\\\":\\\"call.start_failed\\\" あ\",\"array\":[1,true,null,{},[]]}\n",
    "{\"elapsed_ms\":12,\"event\":\"reply.played\",\"frames\":10,\"outcome\":\"played\",\"run_id\":\"run-9\"}\n",
    "{\"event\":\"wake.dropped\",\"origin\":\"timer\",\"reason\":\"SYNTHETIC-PRIVATE\",\"run_id\":\"run-9\"}\n",
    "{\"elapsed_ms\":14,\"event\":\"call.start_failed\",\"stage\":\"SYNTHETIC-PRIVATE\"}\n",
);
const PROJECTED: &[u8] = concat!(
    "wyoming.run_started\trun-9\t-\n",
    "reply.played\trun-9\tplayed\n",
    "wake.dropped\trun-9\tother\n",
    "call.start_failed\t-\t-\n",
    "end\n",
)
.as_bytes();

fn trace_fixture(owner: &str) -> Result<(Fixture, PathBuf, String)> {
    trace_history(owner, HISTORY)
}

fn trace_history(owner: &str, history: &str) -> Result<(Fixture, PathBuf, String)> {
    let fixture = Fixture::without_setup()?;
    let base = if owner == "a2" { "echo" } else { "echo-bridge" };
    let private = fixture.0.join(base).join("private");
    fs::create_dir_all(&private)?;
    fs::set_permissions(&private, fs::Permissions::from_mode(0o700))?;
    let trace = private.join("bridge.trace");
    fs::write(&trace, history)?;
    fs::set_permissions(&trace, fs::Permissions::from_mode(0o600))?;
    let meta = fs::metadata(&trace)?;
    let cursor = format!(
        "{}:{}:{}:{}",
        meta.dev(),
        meta.ino(),
        meta.len(),
        digest(history.as_bytes())
    );
    let shim = fixture.0.join("stat");
    // Retain real identities, sizes, permissions and link counts. Substitute
    // the installed trace owner's UID/GID, and root's for the installed boot
    // binary and its directories, so this fixture needs no privileges.
    fs::write(
        &shim,
        r#"#!/bin/sh
if [ "$1" = -L ]; then follow=-L; shift; fi
case "$2:$3" in
  %u:%g:%a:*/echo | %u:%g:%a:*/echo/bin) exec /usr/bin/stat -c '0:0:%a' "$3" ;;
  %u:%g:%h:%a:*/echo/bin/boot) exec /usr/bin/stat -c '0:0:%h:%a' "$3" ;;
esac
case "$2" in
  %u:%g:%a) /usr/bin/stat -c '9999:9999:%a' "$3" ;;
  %u:%h:%a) /usr/bin/stat -c '9999:%h:%a' "$3" ;;
  %d:%i:%u:%h:%a) /usr/bin/stat -L -c '%d:%i:9999:%h:%a' "$3" ;;
  *) exec /usr/bin/stat ${follow:+"$follow"} "$@" ;;
esac
"#,
    )?;
    fs::set_permissions(shim, fs::Permissions::from_mode(0o700))?;
    Ok((fixture, trace, cursor))
}

fn project(fixture: &Fixture, owner: &str, cursor: &str) -> Result<Output> {
    project_on(
        fixture,
        owner,
        cursor,
        crate::codex_tmp::no_awk::path(&fixture.0, false)?,
    )
}

fn project_on(fixture: &Fixture, owner: &str, cursor: &str, path: std::ffi::OsString) -> Result<Output> {
    use std::process::Stdio;
    let mut child = Command::new("sh")
        .args(["-s", "--"])
        .arg(&fixture.0)
        .args([owner, cursor])
        .env("PATH", path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or("missing observer stdin")?
        .write_all(SCRIPT.as_bytes())?;
    let output = child.wait_with_output()?;
    crate::codex_tmp::no_awk::assert_unused(&fixture.0);
    Ok(output)
}

/// The installed A2 boot binary's `install --sha256`, recorded; the host's
/// sha256sum stands in for the Rust operation that echo-bridge-install tests.
fn installed_boot(fixture: &Fixture) -> Result<PathBuf> {
    let bin = fixture.0.join("echo/bin");
    fs::create_dir_all(&bin)?;
    for dir in [fixture.0.join("echo"), bin.clone()] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755))?;
    }
    let boot = bin.join("boot");
    let log = fixture.0.join("boot-called");
    let log = log.to_str().ok_or("fixture path")?;
    fs::write(
        &boot,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{log}'\n[ \"$*\" = 'install --sha256' ] || exit 2\nexec /usr/bin/sha256sum\n"
        ),
    )?;
    fs::set_permissions(&boot, fs::Permissions::from_mode(0o755))?;
    Ok(boot)
}

#[test]
fn t3_setup_trace_projection_hashes_with_the_installed_boot_on_android_7_1() -> Result {
    // A baseline past one 4 KiB block takes both of dd's reads.
    let history = HISTORY.repeat(70);
    let (fixture, trace, cursor) = trace_history("a2", &history)?;
    installed_boot(&fixture)?;
    let cronos = || crate::codex_tmp::no_awk::path(&fixture.0, true);
    assert_eq!(project_on(&fixture, "a2", &cursor, cronos()?)?.stdout, b"end\n");
    fs::write(&trace, format!("{history}{FRESH}"))?;
    let complete = project_on(&fixture, "a2", &cursor, cronos()?)?;
    assert_eq!(
        (complete.status.code(), complete.stdout.as_slice()),
        (Some(0), PROJECTED)
    );
    // Two prefix checks per read, each hashed by the installed binary.
    let called = || fs::read_to_string(fixture.0.join("boot-called"));
    assert_eq!(called()?, "install --sha256\n".repeat(4));

    fs::write(&trace, format!("{}{FRESH}", history.replacen("run-8", "run-9", 1)))?;
    assert_eq!(project_on(&fixture, "a2", &cursor, cronos()?)?.status.code(), Some(1));
    let calls = called()?;
    assert_eq!(calls, "install --sha256\n".repeat(5));
    // Without an installed binary to trust, nothing hashes the prefix.
    fs::write(&trace, format!("{history}{FRESH}"))?;
    fs::hard_link(fixture.0.join("echo/bin/boot"), fixture.0.join("echo/bin/other"))?;
    assert_eq!(project_on(&fixture, "a2", &cursor, cronos()?)?.status.code(), Some(1));
    assert_eq!(called()?, calls);
    Ok(())
}

#[test]
fn t3_setup_trace_projection_keeps_sha256sum_where_the_device_has_it() -> Result {
    let (fixture, trace, cursor) = trace_fixture("a2")?;
    installed_boot(&fixture)?;
    fs::write(&trace, format!("{HISTORY}{FRESH}"))?;
    assert_eq!(project(&fixture, "a2", &cursor)?.stdout, PROJECTED);
    assert!(!fixture.0.join("boot-called").exists());
    Ok(())
}

#[test]
fn t3_setup_trace_projection_emits_only_ordered_top_level_metadata() -> Result {
    for owner in ["a2", "legacy"] {
        let (fixture, trace, cursor) = trace_fixture(owner)?;
        assert_eq!(project(&fixture, owner, &cursor)?.stdout, b"end\n");
        fs::write(&trace, format!("{HISTORY}{FRESH}{{\"event\":\"other\"}}"))?;
        let torn = project(&fixture, owner, &cursor)?;
        assert_eq!(torn.status.code(), Some(0));
        assert_eq!(torn.stdout, b"end\n");
        fs::OpenOptions::new().append(true).open(&trace)?.write_all(b"\n")?;
        let complete = project(&fixture, owner, &cursor)?;
        assert_eq!(complete.status.code(), Some(0));
        assert_eq!(complete.stdout, PROJECTED);
        assert_eq!(complete.stderr, b"");
    }
    Ok(())
}

#[test]
fn t3_setup_trace_projection_refuses_changed_or_unsafe_sources() -> Result {
    for case in [
        "rewrite",
        "truncate",
        "replace",
        "oversize",
        "owner-mode",
        "hardlink",
        "symlink",
        "duplicate",
    ] {
        let (fixture, trace, cursor) = trace_fixture("a2")?;
        match case {
            "rewrite" => fs::write(&trace, format!("{}{FRESH}", HISTORY.replace("run-8", "run-9")))?,
            "truncate" => fs::write(&trace, b"")?,
            "replace" => {
                fs::rename(&trace, trace.with_extension("old"))?;
                fs::write(&trace, format!("{HISTORY}{FRESH}"))?;
                fs::set_permissions(&trace, fs::Permissions::from_mode(0o600))?;
            }
            "oversize" => fs::OpenOptions::new()
                .write(true)
                .open(&trace)?
                .set_len(2 * 1024 * 1024)?,
            "owner-mode" => fs::set_permissions(&trace, fs::Permissions::from_mode(0o644))?,
            "hardlink" => fs::hard_link(&trace, trace.with_extension("linked"))?,
            "symlink" => {
                let old = trace.with_extension("old");
                fs::rename(&trace, &old)?;
                std::os::unix::fs::symlink(old, &trace)?;
            }
            "duplicate" => fs::write(
                &trace,
                format!("{HISTORY}{FRESH}{{\"event\":\"reply.played\",\"event\":\"other\"}}\n"),
            )?,
            _ => return Err("unknown trace case".into()),
        }
        let output = project(&fixture, "a2", &cursor)?;
        assert_eq!(output.status.code(), Some(1), "{case}");
        assert_eq!(output.stdout, b"", "{case}");
        assert_eq!(output.stderr, b"", "{case}");
    }
    Ok(())
}
