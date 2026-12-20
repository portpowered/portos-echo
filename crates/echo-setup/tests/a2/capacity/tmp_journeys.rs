use super::*;
use crate::codex_tmp::{
    self, API_HOME, API_MARKER, API_TMP, AUTH, CAPABILITIES, LINK_PATHS, LOOKALIKE, PAIRING, PRIMARY_MARKER, TMP,
    assert_frame,
};
use std::{
    os::fd::AsRawFd as _,
    os::unix::{
        fs::{FileTypeExt as _, MetadataExt as _, PermissionsExt as _, symlink},
        net::UnixListener,
    },
};

const FORK: &str = "data/local/echo-bridge/private";
const DEFAULT: &str = "sh -s -- --device install-capacity a2";
const STRICT: &str = "sh -s -- --device install-capacity a2 strict-tmp";
const STRICT_API: &str = "sh -s -- --device install-capacity a2 strict-api-tmp";

const BASE: &str = include_str!("../../../../../scripts/echo-install-setup.sh");
const LAB_CAPABILITY: &[u8] = b"PORTOS_ECHO_A2_LAB_RESIDUE_V1";
const LAB: &str = include_str!("../../../../../scripts/echo-install-lab-residue.sh");
const BYTES: &str = "codex-home/.tmp_bytes=0\ncodex-home/cache_bytes=0\ncodex-home/logs_*.sqlite_bytes=0\nbridge.log_rotations_bytes=0\nbridge.trace_rotations_bytes=0\n";

fn fixture(aliases: bool) -> Result<Fixture> {
    let fixture = Fixture::without_setup()?;
    let private = fixture.0.join(FORK);
    codex_tmp::seed_tmp(&private, aliases)?;
    fs::write(private.join("codex-home/auth.json"), AUTH)?;
    fs::write(private.join(PRIMARY_MARKER), b"")?;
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

fn probe(fixture: &Fixture, route: &[&str]) -> io::Result<Output> {
    codex_tmp::probe(&fixture.0, route)
}

fn assert_refused(output: &Output) {
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, b"");
    assert_eq!(output.stderr, b"");
}

#[test]
fn t3_install_disk_preflight_prunes_only_the_exact_carry_source() -> Result {
    let fixture = fixture(true)?;
    let frame = |route: &[&str], carry, markers| assert_frame(&probe(&fixture, route)?, 1_022_200, carry, markers);
    frame(&["a2"], 71, [true, false])?;
    assert_refused(&probe(&fixture, &["a2", "strict-tmp"])?);
    frame(&["legacy"], 0, [false; 2])?;
    let lookalike = fixture.0.join(FORK).join("codex-home/credentials/tmp");
    fs::create_dir_all(&lookalike)?;
    fs::write(lookalike.join("retained"), b"retained")?;
    frame(&["a2"], 79, [true, false])?;
    fs::create_dir_all(fixture.0.join("data/local/echo/private"))?;
    frame(&["a2"], 0, [false; 2])?;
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

fn verified_bundle(fixture: &Fixture, capabilities: usize, carry_limit: u64) -> Result<(PathBuf, u64)> {
    let mut image = b"synthetic candidate".to_vec();
    image.extend(CAPABILITIES[..capabilities].concat());
    candidate(fixture, &image, carry_limit)
}

fn candidate(fixture: &Fixture, image: &[u8], carry_limit: u64) -> Result<(PathBuf, u64)> {
    let bundle = fixture.bundle()?;
    native(&bundle)?;
    fs::write(bundle.join("bin/echo-bridge"), image)?;
    let manifest_path = bundle.join("MANIFEST");
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(&manifest_path)?)?;
    manifest["files"]["bin/echo-bridge"] = digest(image).into();
    let mut bytes = serde_json::to_vec(&manifest)?;
    let others = fs::metadata(bundle.join("bin/cacert.pem"))?.len() * 2
        + fs::metadata(bundle.join("examples/bridge.echo.toml"))?.len();
    let release = 8 * 1024 - carry_limit;
    bytes.resize(usize::try_from(release - others)? - 3 * image.len(), b' ');
    fs::write(manifest_path, bytes)?;
    Ok((bundle, release))
}

fn assert_install_refused(fixture: &Fixture, bundle: PathBuf, error: &str, probes: &[&str]) -> Result {
    let output = fixture.install().arg("--from-dir").arg(bundle).output()?;
    assert_eq!(output.status.code(), Some(1));
    let result = private_output(&output)?;
    assert_eq!(result["error"], error);
    let calls = fixture.ledger()?;
    assert_eq!(calls.len(), 4 + probes.len(), "{calls:?}");
    assert_eq!(calls[0], ["devices"]);
    assert!(calls[1][3].starts_with("for p in /data/local/echo/bin/.install "));
    assert_eq!(calls[2][3], "getprop ro.product.device 2>/dev/null || true");
    assert_eq!(calls[3][3], "id -ru && id -u");
    assert_eq!(
        calls[4..].iter().map(|call| call[3].as_str()).collect::<Vec<_>>(),
        probes
    );
    writeln!(io::stdout(), "{result} exit=1 probes={} writes=0", probes.len())?;
    Ok(())
}

#[test]
fn t3_install_disk_preflight_rechecks_historical_candidates_with_strict_tmp() -> Result {
    for v1 in [false, true] {
        for aliases in [true, false] {
            let fixture = fixture(aliases)?;
            let (bundle, release) = verified_bundle(&fixture, usize::from(v1), 81)?;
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
fn t3_install_disk_preflight_observes_both_managed_homes() -> Result {
    let fixture = fixture(true)?;
    let private = fixture.0.join(FORK);
    let frame = |carry, markers| assert_frame(&probe(&fixture, &["a2"])?, 1_022_200, carry, markers);
    codex_tmp::seed_api_home(&private, true, true)?;
    frame(93, [true, true])?;
    codex_tmp::set_api_home_setgid(&private)?;
    writeln!(io::stdout(), "Capacity for the mode-2700 API-key home")?;
    frame(93, [true, true])?;
    for tmp in [TMP, API_TMP] {
        codex_tmp::assert_scratch(&private.join(tmp), true)?;
    }
    codex_tmp::assert_api_state(&private, b"memo", true)?;
    assert_eq!(fs::read(private.join("codex-home/auth.json"))?, AUTH);
    assert_eq!(fs::read(private.join("screen-pairing.txt"))?, PAIRING);
    assert_eq!(fs::read(private.join(PRIMARY_MARKER))?, b"");
    fs::remove_file(private.join(codex_tmp::API_AUTH))?;
    frame(85, [true, true])?;
    codex_tmp::assert_api_state(&private, b"memo", false)?;
    fs::write(private.join(codex_tmp::API_AUTH), b"api-auth")?;
    let lookalike = private.join(LOOKALIKE);
    fs::create_dir_all(lookalike.parent().ok_or("lookalike parent")?)?;
    fs::write(&lookalike, b"retained")?;
    frame(101, [true, true])?;
    assert_eq!(fs::read(&lookalike)?, b"retained");
    fs::remove_file(lookalike)?;
    fs::remove_dir_all(private.join(TMP))?;
    frame(93, [false, true])?;
    assert_frame(&probe(&fixture, &["legacy"])?, 1_022_200, 0, [false; 2])?;
    fs::create_dir_all(fixture.0.join("data/local/echo/private"))?;
    frame(0, [false; 2])?;
    writeln!(
        io::stdout(),
        "capacity preserved both sets of source aliases, targets and retained bytes"
    )?;
    Ok(())
}

#[test]
fn t3_install_disk_preflight_counts_an_unmanaged_api_lookalike() -> Result {
    let fixture = fixture(true)?;
    let private = fixture.0.join(FORK);
    codex_tmp::seed_api_home(&private, false, true)?;
    fs::remove_file(private.join(API_MARKER))?;
    assert_frame(&probe(&fixture, &["a2"])?, 1_022_200, 94, [true, false])?;
    fs::write(private.join(API_MARKER), b"api-owner\n")?;
    fs::set_permissions(private.join(API_HOME), fs::Permissions::from_mode(0o755))?;
    assert_frame(&probe(&fixture, &["a2"])?, 1_022_200, 104, [true, false])?;
    codex_tmp::assert_scratch(&private.join(API_TMP), false)?;
    Ok(())
}

#[test]
fn t3_install_disk_preflight_rechecks_primary_only_candidate_with_strict_api_tmp() -> Result {
    for (aliases, error) in [(true, "device_space_unverified"), (false, "insufficient_device_space")] {
        let fixture = fixture(true)?;
        let private = fixture.0.join(FORK);
        codex_tmp::seed_api_home(&private, aliases, true)?;
        let (bundle, release) = verified_bundle(&fixture, 2, 100)?;
        let free = 64 * 1024 + 8;
        fs::write(fixture.0.join("free-kib"), free.to_string())?;
        assert_frame(&probe(&fixture, &["a2"])?, free, 93, [true, true])?;
        let strict = probe(&fixture, &["a2", "strict-api-tmp"])?;
        if aliases {
            assert_refused(&strict);
        } else {
            assert_frame(&strict, free, 104, [true, false])?;
        }
        assert_install_refused(&fixture, bundle, error, &[DEFAULT, STRICT_API])?;
        codex_tmp::assert_scratch(&private.join(TMP), true)?;
        codex_tmp::assert_scratch(&private.join(API_TMP), aliases)?;
        writeln!(
            io::stdout(),
            "V1+V2 aliases={aliases}: release={release}, strict-api-tmp request=1, error={error}, writes=0"
        )?;
    }
    Ok(())
}

#[test]
fn t3_install_disk_preflight_refuses_retained_and_root_links() -> Result {
    let unmanaged = "codex-home-api-key/tmp/alias";
    for fault in LINK_PATHS.into_iter().chain([unmanaged]) {
        let fixture = fixture(true)?;
        let (bundle, _) = verified_bundle(&fixture, 3, 100)?;
        let private = fixture.0.join(FORK);
        codex_tmp::seed_api_home(&private, fault != unmanaged, true)?;
        if fault == unmanaged {
            fs::remove_file(private.join(API_MARKER))?;
        }
        let (link, target, sentinel) = codex_tmp::inject_link(&private, fault)?;
        assert_refused(&probe(&fixture, &["a2"])?);
        assert_install_refused(&fixture, bundle, "device_space_unverified", &[DEFAULT])?;
        if matches!(fault, API_HOME | API_TMP) {
            fs::create_dir_all(fixture.0.join("data/local/echo/private"))?;
            writeln!(io::stdout(), "Retained A2 private with unused fork link at {fault}")?;
            assert_frame(&probe(&fixture, &["a2"])?, 1_022_200, 0, [false; 2])?;
        }
        assert_eq!(fs::read_link(link)?, target);
        assert_eq!(fs::read(sentinel)?, AUTH);
        writeln!(
            io::stdout(),
            "{fault:?} under private: probe exit=1 stdout=empty stderr=empty, device_space_unverified, writes=0, link and target unchanged"
        )?;
    }
    Ok(())
}

fn owner_dir(private: &Path) -> Result<PathBuf> {
    let owner = private.join("bridge.toml.lab-owner");
    fs::create_dir(&owner)?;
    fs::set_permissions(private, fs::Permissions::from_mode(0o700))?;
    fs::set_permissions(&owner, fs::Permissions::from_mode(0o700))?;
    Ok(owner)
}

fn stopped_processes(root: &Path) -> Result {
    fs::create_dir_all(root.join("proc/1/fd"))?;
    fs::write(root.join("proc/1/stat"), "1 (init) S\n")?;
    fs::write(root.join("proc/1/comm"), "init\n")?;
    Ok(())
}

fn fifo(path: &Path) -> Result {
    assert!(Command::new("mkfifo").args(["-m", "600"]).arg(path).status()?.success());
    Ok(())
}

fn lab_fixture(fixture: &Fixture) -> Result {
    let private = fixture.0.join(FORK);
    let owner = owner_dir(&private)?;
    stopped_processes(&fixture.0)?;
    for (leaf, peer, bytes) in [
        ("config", "bridge.toml", b"fork config".as_slice()),
        ("1", "trace.jsonl", b"fork trace"),
        ("3", "lab-holder.pid", b"4000000\n"),
        ("4", "lab-stdout.log", b"stdout"),
        ("5", "lab-stderr.log", b"stderr"),
    ] {
        fs::write(owner.join(leaf), bytes)?;
        fs::set_permissions(owner.join(leaf), fs::Permissions::from_mode(0o600))?;
        fs::hard_link(owner.join(leaf), private.join(peer))?;
    }
    fifo(&owner.join("2"))?;
    fs::hard_link(owner.join("2"), private.join("lab-stdin"))?;
    Ok(())
}

fn stopped_frame(fixture: &Fixture, retained: usize, marker: &str) -> Result {
    let output = lab_command(&fixture.0.join("data/local"), "setup_install_capacity", &["a2"])?;
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stderr, b"");
    let frame = String::from_utf8(output.stdout)?;
    assert_eq!(
        frame,
        format!(
            "disk_free_kib=1022200\ncarry_present_bytes={retained}\ncarry_filtered_bytes={retained}\n{BYTES}lab_residue=stopped\n{marker}"
        )
    );
    writeln!(io::stdout(), "{frame}")?;
    Ok(())
}

fn holder_process(root: &Path, comm: &str, fifo: &Path) -> Result {
    let process = root.join("proc/4000000");
    fs::create_dir_all(process.join("fd"))?;
    fs::write(process.join("comm"), comm)?;
    if comm == "sleep\n" {
        symlink(fifo, process.join("fd/1"))?;
    }
    Ok(())
}

#[test]
fn t3_install_disk_preflight_admits_only_a_stopped_supported_lab() -> Result {
    // Each case is an independent fixture walked by the real, fork-heavy shell;
    // run them side by side instead of one after another.
    std::thread::scope(|scope| -> Result {
        let cases = [
            ("supported layout", "a2_lab_residue_unsupported"),
            ("active", "a2_lab_launcher_active"),
            ("reused pid", "a2_lab_residue_unverified"),
            ("empty pid", "a2_lab_residue_unverified"),
            ("extra member", "a2_lab_residue_unverified"),
            ("lost process view", "a2_lab_residue_unverified"),
            ("replaced peer", "a2_lab_residue_unverified"),
        ]
        .map(|(fault, error)| scope.spawn(move || lab_case(fault, error).map_err(|failure| failure.to_string())));
        for case in cases {
            case.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))?;
        }
        Ok(())
    })
}

fn lab_case(fault: &str, error: &str) -> Result {
    let fixture = fixture(true)?;
    lab_fixture(&fixture)?;
    let private = fixture.0.join(FORK);
    stopped_frame(
        &fixture,
        71 + b"fork config".len() + b"fork trace".len(),
        "codex-home/tmp_pruned=1\n",
    )?;
    match fault {
        "supported layout" => {}
        "active" => holder_process(&fixture.0, "sleep\n", &private.join("lab-stdin"))?,
        "reused pid" => holder_process(&fixture.0, "other\n", &private.join("lab-stdin"))?,
        "empty pid" => fs::write(private.join("lab-holder.pid"), b"")?,
        "extra member" => fs::write(private.join("bridge.toml.lab-owner/secret"), b"unknown")?,
        "lost process view" => fs::remove_file(fixture.0.join("proc/1/stat"))?,
        _ => {
            fs::remove_file(private.join("lab-stdout.log"))?;
            fs::write(private.join("lab-stdout.log"), b"replacement")?;
        }
    }
    let (bundle, _) = verified_bundle(&fixture, 1, 81)?;
    assert_install_refused(&fixture, bundle, error, &[DEFAULT])?;
    assert_eq!(fs::read(private.join("trace.jsonl"))?, b"fork trace");
    Ok(())
}

#[test]
fn t3_install_disk_preflight_checks_lab_when_a2_reuses_retained_private() -> Result {
    for (comm, error) in [
        ("sleep\n", "a2_lab_launcher_active"),
        ("other\n", "a2_lab_residue_unverified"),
    ] {
        let fixture = fixture(true)?;
        lab_fixture(&fixture)?;
        let retained = fixture.0.join("data/local/echo/private");
        fs::create_dir_all(&retained)?;
        fs::write(retained.join("sentinel"), b"retired A2 data")?;
        stopped_frame(&fixture, 0, "")?;

        let private = fixture.0.join(FORK);
        let fifo = private.join("lab-stdin");
        let inode = fs::symlink_metadata(&fifo)?.ino();
        holder_process(&fixture.0, comm, &fifo)?;
        let image = [CAPABILITIES[0], LAB_CAPABILITY].concat();
        let (bundle, _) = candidate(&fixture, &image, 81)?;
        assert_install_refused(&fixture, bundle, error, &[DEFAULT])?;
        assert_eq!(fs::read(retained.join("sentinel"))?, b"retired A2 data");
        assert_eq!(fs::read(private.join("trace.jsonl"))?, b"fork trace");
        assert_eq!(fs::symlink_metadata(&fifo)?.ino(), inode);
    }
    Ok(())
}

#[test]
fn t3_install_disk_preflight_rechecks_tmp_on_a_residue_capable_candidate() -> Result {
    let fixture = fixture(true)?;
    lab_fixture(&fixture)?;
    let image = [CAPABILITIES[0], LAB_CAPABILITY].concat();
    let (bundle, _) = candidate(&fixture, &image, 81)?;
    assert_install_refused(&fixture, bundle, "device_space_unverified", &[DEFAULT, STRICT])
}

fn lab_command(data: &Path, operation: &str, args: &[&str]) -> Result<Output> {
    let mut path = data.join("../..").into_os_string();
    path.push(":/usr/bin:/bin");
    Ok(Command::new("sh")
        .args(["-c", &format!("{LAB}\n{BASE}\n{operation} \"$@\""), "sh"])
        .arg(data)
        .args(args)
        .env("PATH", path)
        .env("ECHO_SETUP_TEST_FREE_KIB", "1022200")
        .output()?)
}

#[track_caller]
fn assert_lab_recovery_status(data: &Path, leaf: &str, identity: &str, expected: i32) -> Result {
    let output = lab_command(data, "setup_recover_lab_fifo", &[leaf, identity])?;
    assert_eq!(output.status.code(), Some(expected));
    Ok(())
}

#[test]
fn t3_install_disk_preflight_quarantines_only_the_observed_singleton() -> Result {
    for (leaf, other) in [
        ("lab-stdin", "bridge.toml.lab-owner/2"),
        ("bridge.toml.lab-owner/2", "lab-stdin"),
    ] {
        let fixture = fixture(true)?;
        lab_fixture(&fixture)?;
        let data = fixture.0.join("data/local");
        let private = fixture.0.join(FORK);
        let source = private.join(leaf);
        fs::remove_file(private.join(other))?;
        let before = fs::symlink_metadata(&source)?;
        let identity = format!("{}:{}", before.dev(), before.ino());
        let (bundle, _) = verified_bundle(&fixture, 1, 81)?;
        assert_install_refused(&fixture, bundle, "a2_lab_residue_unverified", &[DEFAULT])?;
        let stale = "0:0"; // lint-rules: allow-literal inert synthetic device and inode for a stale FIFO observation
        assert_lab_recovery_status(&data, leaf, stale, 1)?;
        holder_process(&fixture.0, "sleep\n", &source)?;
        assert_lab_recovery_status(&data, leaf, &identity, 1)?;
        fs::remove_dir_all(fixture.0.join("proc/4000000"))?;
        let quarantine = data.join(".echo-lab-quarantine");
        symlink(&private, &quarantine)?;
        assert_lab_recovery_status(&data, leaf, &identity, 1)?;
        assert_eq!(fs::read_link(&quarantine)?, private);
        fs::remove_file(&quarantine)?;
        assert_eq!(fs::symlink_metadata(&source)?.ino(), before.ino());
        assert_lab_recovery_status(&data, leaf, &identity, 0)?;
        assert!(fs::symlink_metadata(&source).is_err());
        let moved = fs::symlink_metadata(quarantine.join("lab-stdin"))?;
        assert_eq!(
            (moved.dev(), moved.ino(), moved.nlink()),
            (before.dev(), before.ino(), 1)
        );
        assert!(moved.file_type().is_fifo());
        assert_eq!(fs::read(private.join("bridge.toml"))?, b"fork config");
        stopped_frame(
            &fixture,
            71 + b"fork config".len() + b"fork trace".len(),
            "codex-home/tmp_pruned=1\n",
        )?;
        writeln!(
            io::stdout(),
            "{leaf}: stale identity, renewed activity and occupied quarantine refused, FIFO inode preserved"
        )?;
    }
    Ok(())
}

#[test]
fn t3_install_disk_preflight_refuses_unknown_retained_special_files() -> Result {
    for kind in ["FIFO", "socket"] {
        let fixture = fixture(true)?;
        let (bundle, _) = verified_bundle(&fixture, 1, 81)?;
        let path = fixture.0.join(FORK).join("retained-special");
        let _listener = if kind == "socket" {
            // Keep the bind address within Linux's sockaddr_un limit under any TMPDIR.
            let private = fs::File::open(fixture.0.join(FORK))?;
            Some(UnixListener::bind(format!(
                "/proc/self/fd/{}/retained-special",
                private.as_raw_fd()
            ))?)
        } else {
            fifo(&path)?;
            None
        };
        assert_refused(&probe(&fixture, &["a2"])?);
        assert_install_refused(&fixture, bundle, "device_space_unverified", &[DEFAULT])?;
        assert_eq!(fs::read(fixture.0.join(FORK).join("codex-home/auth.json"))?, AUTH);
    }
    Ok(())
}
