use super::*;
use crate::codex_tmp::{self, AUTH, PAIRING, TMP};
use std::{
    os::unix::fs::{PermissionsExt as _, symlink},
    process::Stdio,
};

const FORK: &str = "data/local/echo-bridge/private";
const V1: &[u8] = b"PORTOS_ECHO_A2_PRIVATE_CARRY_FILTER_V1";
const DEFAULT: &str = "sh -s -- --device install-capacity a2";
const STRICT: &str = "sh -s -- --device install-capacity a2 strict-tmp";
const BASE: &str = include_str!("../../../../../scripts/echo-install-setup.sh");
const BYTES: &str = "codex-home/.tmp_bytes=0\ncodex-home/cache_bytes=0\ncodex-home/logs_*.sqlite_bytes=0\nbridge.log_rotations_bytes=0\nbridge.trace_rotations_bytes=0\n";

fn fixture(aliases: bool) -> Result<Fixture> {
    let fixture = Fixture::without_setup()?;
    let private = fixture.0.join(FORK);
    codex_tmp::seed_tmp(&private, aliases)?;
    fs::write(private.join("codex-home/auth.json"), AUTH)?;
    fs::write(private.join("screen-pairing.txt"), PAIRING)?;
    let df = fixture.0.join("df");
    fs::write(
        &df,
        "#!/bin/sh\ntest \"$1 $2\" = '-k /data/local' || exit 1\nprintf 'header\ndata 2000000 0 %s 0%% /data\n' \"${ECHO_SETUP_TEST_FREE_KIB:?}\"\n",
    )?;
    fs::set_permissions(df, fs::Permissions::from_mode(0o700))?;
    fs::write(fixture.0.join("free-kib"), "1022200")?;
    Ok(fixture)
}

fn probe(fixture: &Fixture, route: &[&str]) -> Result<Output> {
    let mut path = fixture.0.as_os_str().to_owned();
    path.push(":/usr/bin:/bin");
    let source = BASE.replace(
        "setup_install_capacity /data/local ",
        "setup_install_capacity \"$FIXTURE_DATA\" ",
    );
    let mut child = Command::new("sh")
        .args(["-se", "--", "install-capacity"])
        .args(route)
        .env("PATH", path)
        .env("FIXTURE_DATA", fixture.0.join("data/local"))
        .env(
            "ECHO_SETUP_TEST_FREE_KIB",
            fs::read_to_string(fixture.0.join("free-kib"))?,
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    writeln!(
        child.stdin.take().ok_or("missing probe stdin")?,
        "{source}\nsetup_observation \"$@\""
    )?;
    Ok(child.wait_with_output()?)
}

fn assert_frame(output: Output, carry: u64, marker: bool) -> Result {
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let marker = if marker { "codex-home/tmp_pruned=1\n" } else { "" };
    let stdout = String::from_utf8(output.stdout)?;
    assert_eq!(
        stdout,
        format!("disk_free_kib=1022200\ncarry_present_bytes={carry}\ncarry_filtered_bytes={carry}\n{BYTES}{marker}")
    );
    writeln!(io::stdout(), "probe exit=0 stderr=empty\n{stdout}")?;
    Ok(())
}

fn assert_refused(output: &Output) {
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty() && output.stderr.is_empty(), "{output:?}");
}

#[test]
fn t3_install_disk_preflight_prunes_only_the_exact_carry_source() -> Result {
    let fixture = fixture(true)?;
    assert_frame(probe(&fixture, &["a2"])?, 71, true)?;
    assert_refused(&probe(&fixture, &["a2", "strict-tmp"])?);
    assert_frame(probe(&fixture, &["legacy"])?, 0, false)?;
    let lookalike = fixture.0.join(FORK).join("codex-home/credentials/tmp");
    fs::create_dir_all(&lookalike)?;
    fs::write(lookalike.join("retained"), b"retained")?;
    assert_frame(probe(&fixture, &["a2"])?, 79, true)?;
    fs::create_dir_all(fixture.0.join("data/local/echo/private"))?;
    assert_frame(probe(&fixture, &["a2"])?, 0, false)?;
    let private = fixture.0.join(FORK);
    fs::rename(private.join(TMP), private.join("tmp-destination"))?;
    symlink(private.join("tmp-destination"), private.join(TMP))?;
    assert_refused(&probe(&fixture, &["a2"])?);
    writeln!(
        io::stdout(),
        "exact tmp link with retained target: exit=1 stdout=empty stderr=empty"
    )?;
    Ok(())
}

fn verified_bundle(fixture: &Fixture, v1: bool) -> Result<(PathBuf, u64)> {
    let bundle = fixture.bundle()?;
    native(&bundle)?;
    let image = if v1 { V1 } else { b"historical candidate" };
    fs::write(bundle.join("bin/echo-bridge"), image)?;
    let manifest_path = bundle.join("MANIFEST");
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(&manifest_path)?)?;
    manifest["files"]["bin/echo-bridge"] = digest(image).into();
    let mut bytes = serde_json::to_vec(&manifest)?;
    let others = fs::metadata(bundle.join("bin/codex-app-server"))?.len() * 2
        + fs::metadata(bundle.join("bin/cacert.pem"))?.len() * 2
        + fs::metadata(bundle.join("examples/bridge.echo.toml"))?.len();
    let release = 8 * 1024 - 81;
    bytes.resize(usize::try_from(release - others)? - 3 * image.len(), b' ');
    fs::write(manifest_path, bytes)?;
    Ok((bundle, release))
}

fn assert_install_refused(fixture: &Fixture, bundle: PathBuf, error: &str, probes: &[&str]) -> Result {
    let output = fixture.install().arg("--from-dir").arg(bundle).output()?;
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(private_output(&output)?["error"], error);
    let calls = fixture.ledger()?;
    assert_eq!(calls.len(), 3 + probes.len(), "{calls:?}");
    assert_eq!(calls[0], ["devices"]);
    assert!(calls[1][3].starts_with("for p in /data/local/echo/bin/.install "));
    assert_eq!(calls[2][3], "id -ru && id -u");
    assert_eq!(
        calls[3..].iter().map(|call| call[3].as_str()).collect::<Vec<_>>(),
        probes
    );
    Ok(())
}

#[test]
fn t3_install_disk_preflight_rechecks_historical_candidates_with_strict_tmp() -> Result {
    for v1 in [false, true] {
        for aliases in [true, false] {
            let fixture = fixture(aliases)?;
            let (bundle, release) = verified_bundle(&fixture, v1)?;
            fs::write(fixture.0.join("free-kib"), (64 * 1024 + 8).to_string())?;
            let error = if aliases {
                "device_space_unverified"
            } else {
                "insufficient_device_space"
            };
            assert_install_refused(&fixture, bundle, error, &[DEFAULT, STRICT])?;
            writeln!(
                io::stdout(),
                "historical v1={v1} aliases={aliases}: release={release}, strict request=1, error={error}, writes=0"
            )?;
        }
    }
    Ok(())
}

#[test]
fn t3_install_disk_preflight_refuses_retained_and_root_links() -> Result {
    for fault in ["credentials", "tmp", "private"] {
        let fixture = fixture(true)?;
        let (bundle, _) = verified_bundle(&fixture, true)?;
        let private = fixture.0.join(FORK);
        let (link, target) = match fault {
            "credentials" => (
                private.join("codex-home/credentials"),
                private.join("codex-home/auth.json"),
            ),
            "tmp" => {
                let target = private.join("moved-tmp");
                fs::rename(private.join(TMP), &target)?;
                (private.join(TMP), target)
            }
            _ => {
                let target = fixture.0.join("moved-private");
                fs::rename(&private, &target)?;
                (private, target)
            }
        };
        symlink(&target, &link)?;
        assert_refused(&probe(&fixture, &["a2"])?);
        assert_install_refused(&fixture, bundle, "device_space_unverified", &[DEFAULT])?;
        let sentinel = match fault {
            "tmp" => target.join("arg0/codex-arg0XXXX/codex-app-server"),
            "private" => target.join("codex-home/auth.json"),
            _ => target,
        };
        assert_eq!(
            fs::read(sentinel)?,
            if fault == "tmp" {
                b"elevenbytes".as_slice()
            } else {
                AUTH
            }
        );
        writeln!(
            io::stdout(),
            "{fault}: probe exit=1 stdout=empty stderr=empty, device_space_unverified, writes=0"
        )?;
    }
    Ok(())
}
