//! Synthetic Codex startup entries shared by the capacity and transaction witnesses.
use std::{
    fs, io,
    io::Write as _,
    os::unix::fs::{PermissionsExt as _, symlink},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

#[path = "../../support/no_awk.rs"]
pub mod no_awk;

pub const TMP: &str = "codex-home/tmp";
pub const API_HOME: &str = "codex-home-api-key";
pub const API_TMP: &str = "codex-home-api-key/tmp";
pub const API_MARKER: &str = "codex-home-api-key/.echo-codex-api-key-owner";
pub const API_AUTH: &str = "codex-home-api-key/auth.json";
pub const API_MEMO: &str = "codex-home-api-key/work/memo";
pub const PRIMARY_MARKER: &str = "codex-home/.echo-codex-owner";
pub const LOOKALIKE: &str = "codex-home-api-key/credentials/tmp/retained";
pub const AUTH: &[u8; 7] = b"fixture";
pub const PAIRING: &[u8; 64] = &[b'a'; 64];
pub const CAPABILITIES: [&[u8]; 3] = [
    b"PORTOS_ECHO_A2_PRIVATE_CARRY_FILTER_V1",
    b"PORTOS_ECHO_A2_PRIVATE_CARRY_TMP_V2",
    b"PORTOS_ECHO_A2_PRIVATE_CARRY_API_KEY_TMP_V3",
];
pub const LINK_PATHS: [&str; 8] = [
    "",
    "codex-home",
    TMP,
    "codex-home/credentials",
    API_HOME,
    API_TMP,
    "codex-home-api-key/work/retained-link",
    "codex-home-api-key/credentials/tmp/retained-link",
];
pub const SCRATCH_BIN: &str = "arg0/codex-arg0XXXX/codex-app-server";
const LINKS: [&str; 3] = ["apply_patch", "applypatch", "codex-execve-wrapper"];
const ADAPTER: &str = include_str!("../../../../../scripts/echo-install-setup.sh");
const CLASSES: &str = "codex-home/.tmp_bytes=0\ncodex-home/cache_bytes=0\ncodex-home/logs_*.sqlite_bytes=0\nbridge.log_rotations_bytes=0\nbridge.trace_rotations_bytes=0\n";

pub fn probe(root: &Path, route: &[&str]) -> io::Result<Output> {
    let path = no_awk::path(root)?;
    let source = ADAPTER.replace(
        "setup_install_capacity /data/local ",
        "setup_install_capacity \"$FIXTURE_DATA\" ",
    );
    let mut child = Command::new("sh")
        .args(["-se", "--", "install-capacity"])
        .args(route)
        .env("PATH", path)
        .env("FIXTURE_DATA", root.join("data/local"))
        .env("ECHO_SETUP_TEST_FREE_KIB", fs::read_to_string(root.join("free-kib"))?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    writeln!(
        child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing probe stdin"))?,
        "{source}\nsetup_observation \"$@\""
    )?;
    let output = child.wait_with_output()?;
    no_awk::assert_unused(root);
    Ok(output)
}

pub fn assert_frame(output: &Output, free: u64, carry: u64, [primary, api]: [bool; 2]) -> io::Result<()> {
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stderr, b"");
    let primary = if primary { "codex-home/tmp_pruned=1\n" } else { "" };
    let api = if api { "codex-home-api-key/tmp_pruned=1\n" } else { "" };
    let expected = format!(
        "disk_free_kib={free}\ncarry_present_bytes={carry}\ncarry_filtered_bytes={carry}\n{CLASSES}{primary}{api}"
    );
    assert_eq!(output.stdout, expected.as_bytes());
    writeln!(io::stdout(), "probe exit=0 stderr=empty\n{expected}")
}

pub fn seed_tmp(private: &Path, with_aliases: bool) -> io::Result<()> {
    seed_scratch(&private.join(TMP), with_aliases)
}

pub fn seed_api_home(private: &Path, with_aliases: bool, with_auth: bool) -> io::Result<()> {
    fs::create_dir_all(private.join("codex-home-api-key/work"))?;
    fs::set_permissions(private.join(API_HOME), fs::Permissions::from_mode(0o700))?;
    fs::write(private.join(API_MARKER), b"api-owner\n")?;
    fs::write(private.join(API_MEMO), b"memo")?;
    if with_auth {
        fs::write(private.join(API_AUTH), b"api-auth")?;
    }
    seed_scratch(&private.join(API_TMP), with_aliases)
}

pub fn set_api_home_setgid(private: &Path) -> io::Result<()> {
    let home = private.join(API_HOME);
    fs::set_permissions(&home, fs::Permissions::from_mode(0o2700))?;
    assert_eq!(fs::metadata(home)?.permissions().mode() & 0o7777, 0o2700);
    Ok(())
}

pub fn assert_api_state(private: &Path, memo: &[u8], with_auth: bool) -> io::Result<()> {
    assert_eq!(fs::read(private.join(API_MARKER))?, b"api-owner\n");
    assert_eq!(fs::read(private.join(API_MEMO))?, memo);
    if with_auth {
        assert_eq!(fs::read(private.join(API_AUTH))?, b"api-auth");
    } else {
        assert!(matches!(
            fs::symlink_metadata(private.join(API_AUTH)),
            Err(error) if error.kind() == io::ErrorKind::NotFound
        ));
    }
    Ok(())
}

fn seed_scratch(tmp: &Path, with_aliases: bool) -> io::Result<()> {
    let binary = tmp.join(SCRATCH_BIN);
    fs::create_dir_all(tmp.join("arg0/codex-arg0XXXX"))?;
    fs::write(&binary, b"elevenbytes")?;
    if with_aliases {
        for link in LINKS {
            symlink("codex-app-server", binary.with_file_name(link))?;
        }
    }
    Ok(())
}

pub fn assert_scratch(tmp: &Path, with_aliases: bool) -> io::Result<()> {
    let binary = tmp.join(SCRATCH_BIN);
    assert_eq!(fs::read(&binary)?, b"elevenbytes");
    if with_aliases {
        for name in LINKS {
            let link = binary.with_file_name(name);
            assert_eq!(fs::read_link(&link)?, Path::new("codex-app-server"));
            assert_eq!(fs::read(link)?, b"elevenbytes");
        }
    }
    Ok(())
}

pub fn inject_link(private: &Path, relative: &str) -> io::Result<(PathBuf, PathBuf, PathBuf)> {
    let fork = private.parent().ok_or_else(|| io::Error::other("missing fork root"))?;
    let target = fork.join("link-target");
    let link = if relative.is_empty() {
        private.to_path_buf()
    } else {
        private.join(relative)
    };
    if link.is_dir() {
        fs::rename(&link, &target)?;
    } else {
        fs::create_dir(&target)?;
        fs::create_dir_all(link.parent().ok_or_else(|| io::Error::other("missing link parent"))?)?;
    }
    let sentinel = target.join("sentinel");
    fs::write(&sentinel, AUTH)?;
    symlink(&target, &link)?;
    Ok((link, target, sentinel))
}
