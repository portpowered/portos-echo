//! T3 witness for the installer-authored projection, run by the host's sh.
use super::*;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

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
    let fixture = Fixture::without_setup()?;
    let base = if owner == "a2" { "echo" } else { "echo-bridge" };
    let private = fixture.0.join(base).join("private");
    fs::create_dir_all(&private)?;
    fs::set_permissions(&private, fs::Permissions::from_mode(0o700))?;
    let trace = private.join("bridge.trace");
    fs::write(&trace, HISTORY)?;
    fs::set_permissions(&trace, fs::Permissions::from_mode(0o600))?;
    let meta = fs::metadata(&trace)?;
    let cursor = format!(
        "{}:{}:{}:{}",
        meta.dev(),
        meta.ino(),
        meta.len(),
        digest(HISTORY.as_bytes())
    );
    let shim = fixture.0.join("stat");
    // Retain real identities, sizes, permissions and link counts. Substitute
    // the installed trace owner's UID/GID so this fixture needs no privileges.
    fs::write(
        &shim,
        r#"#!/bin/sh
if [ "$1" = -L ]; then follow=-L; shift; fi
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
    use std::process::Stdio;
    let mut child = Command::new("sh")
        .args(["-s", "--"])
        .arg(&fixture.0)
        .args([owner, cursor])
        .env(
            "PATH",
            std::env::join_paths([fixture.0.as_path(), Path::new("/usr/bin"), Path::new("/bin")])?,
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or("missing observer stdin")?
        .write_all(SCRIPT.as_bytes())?;
    Ok(child.wait_with_output()?)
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
