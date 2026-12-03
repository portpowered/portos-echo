//! Native takeover through a prebuilt Linux transaction and synthetic rooted device.
use super::*;
use std::{
    io::Write as _,
    os::unix::fs::{PermissionsExt as _, symlink},
    path::{Path, PathBuf},
};

#[path = "capacity/codex_tmp.rs"]
mod codex_tmp;
use codex_tmp::{API_MARKER, API_TMP, AUTH, CAPABILITIES, LINK_PATHS, PAIRING, TMP};

#[path = "takeover/handback.rs"]
mod handback;

const FORK: &str = "data/local/echo-bridge";
const A2: &str = "data/local/echo";
const CAPABILITY: &[u8] = CAPABILITIES[0];
const CONFIG: &str = include_str!("../../../../examples/bridge.echo.toml");

const DISPOSABLE: [&str; 9] = [
    "private/codex-home/.tmp/partial",
    "private/codex-home/cache/remote_plugin_catalog/index",
    "private/codex-home/logs_2.sqlite",
    "private/codex-home/logs_2.sqlite-wal",
    "private/codex-home/logs_2.sqlite-shm",
    "private/bridge.log.1",
    "private/bridge.log.2",
    "private/bridge.trace.1",
    "private/bridge.trace.2",
];
const RETAINED: [(&str, &[u8]); 8] = [
    ("private/codex-home/auth.json", b"synthetic Codex auth"),
    ("private/codex-home/installation_id", b"synthetic Codex installation"),
    ("private/portos/grant.json", b"synthetic grant"),
    ("private/credentials/logs_2.sqlite", b"synthetic credential lookalike"),
    ("private/bridge.log", b"active log contents"),
    ("private/screen-pairing.txt", &[b'a'; 64]),
    ("home/settings.toml", b"# synthetic user settings"),
    ("home/prompts/voice.md", b"synthetic prompt"),
];

pub(super) fn driver() -> Test<PathBuf> {
    std::env::var_os("ECHO_SETUP_TEST_C1_DRIVER")
        .map(PathBuf::from)
        .ok_or("missing prebuilt echo-bridge test".into())
}

fn report(message: &str) -> Test {
    writeln!(std::io::stdout(), "{message}").map_err(Into::into)
}

fn write(path: &Path, bytes: &[u8]) -> Test {
    fs::create_dir_all(path.parent().ok_or("missing fixture parent")?)?;
    fs::write(path, bytes)?;
    Ok(())
}

fn seed_fork(root: &Scratch, free_kib: u64) -> Test {
    write(&root.0.join("fork-fixture"), b"")?;
    write(
        &root.0.join("system/etc/init/hassmic.rc"),
        b"service hassmic /system/bin/sh /system/hassmic/boot.sh satellite\nservice hassmic_fw /system/bin/sh /system/hassmic/boot.sh firewall\n",
    )?;
    fs::write(root.0.join("free-kib"), free_kib.to_string())?;
    let df = root.0.join("df");
    fs::write(
        &df,
        "#!/bin/sh\ntest \"$1 $2\" = '-k /data/local' || exit 1\nprintf 'header\ndata 2000000 0 %s 0%% /data\n' \"${ECHO_SETUP_TEST_FREE_KIB:?}\"\n",
    )?;
    fs::set_permissions(df, fs::Permissions::from_mode(0o700))?;
    for leaf in ["private", "home"] {
        let dir = root.0.join(FORK).join(leaf);
        fs::create_dir_all(&dir)?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn seed_native_fork(root: &Scratch, executable: &Path, free_kib: u64) -> Test {
    make_native(root)?;
    seed_device(root, executable)?;
    seed_fork(root, free_kib)
}

async fn install(root: &Scratch, options: &mut Options) -> Test {
    let _service = ready(root)?;
    let server = serve_release(options, bundle_archive(root, None)?).await?;
    let messages = run_setup(root, options).await?;
    server.await??;
    assert_c1_dispatch(root)?;
    assert_eq!(
        messages,
        [
            STEPS[0],
            STEPS[1],
            STEPS[2],
            "TEST-CODE",
            "TEST-LINK",
            STEPS[3],
            "Doctor: 5/5 device checks passed."
        ]
    );
    assert_eq!(fs::read(root.0.join("boot-count"))?, b"1");
    Ok(())
}

#[tokio::test]
#[ignore = "requires the prebuilt Linux echo-bridge transaction test executable"]
async fn t3_c1_install_native_transaction_filters_private_carry() -> Test {
    let executable = driver()?;
    let capability = candidate_markers(&executable, &[CAPABILITY])?;
    let (root, mut options) = quickstart_fixture()?;
    native_fixture::make_native_with(&root, &capability)?;
    seed_device(&root, &executable)?;
    seed_fork(&root, 1_363_148)?;
    let source = root.0.join(FORK);
    let target = root.0.join(A2);
    let canonical = CONFIG
        .replace("/data/local/echo-bridge/", "/data/local/echo/")
        .replace(
            "/data/local/echo/codex-app-server",
            "/data/local/echo/bin/codex-app-server",
        )
        .replace("/data/local/echo/cacert.pem", "/data/local/echo/bin/cacert.pem");
    let config: toml::Table = canonical.parse()?;
    let config = toml::to_string(&config)?;
    write(&source.join("private/bridge.toml"), config.as_bytes())?;
    for (leaf, bytes) in RETAINED {
        write(&source.join(leaf), bytes)?;
    }
    for leaf in DISPOSABLE {
        write(&source.join(leaf), leaf.as_bytes())?;
    }
    install(&root, &mut options).await?;
    assert_eq!(fs::read(target.join("private/bridge.toml"))?, config.as_bytes());
    assert_eq!(fs::read(source.join("private/bridge.toml"))?, config.as_bytes());
    for (leaf, bytes) in RETAINED {
        assert_eq!(fs::read(source.join(leaf))?, bytes, "{leaf}");
        assert_eq!(fs::read(target.join(leaf))?, bytes, "{leaf}");
    }
    for leaf in DISPOSABLE {
        assert_eq!(fs::read(source.join(leaf))?, leaf.as_bytes());
        assert!(!target.join(leaf).exists(), "{leaf}");
    }
    for leaf in ["codex-home/.tmp", "codex-home/cache"] {
        assert!(!target.join("private").join(leaf).exists(), "{leaf}");
    }
    report("F05: free_kib=1363148, disposable classes copied=0/9, retained byte matches=9/9, fork unchanged")
}

#[tokio::test]
#[ignore = "requires the prebuilt Linux echo-bridge transaction test executable"]
async fn t3_c1_install_native_transaction_remaps_saved_configs() -> Test {
    let executable = driver()?;
    let (root, mut options) = quickstart_fixture()?;
    seed_native_fork(&root, &executable, 1_363_148)?;
    let configs = [
        "bridge.toml",
        "last-good/current/bridge.toml",
        "snapshots/before/bridge.toml",
    ];
    let legacy = root.0.join(FORK).join("private");
    for leaf in configs {
        write(&legacy.join(leaf), CONFIG.as_bytes())?;
    }
    install(&root, &mut options).await?;
    for leaf in configs {
        let bytes = fs::read_to_string(root.0.join(A2).join("private").join(leaf))?;
        let config: toml::Table = bytes.parse()?;
        for (section, key, expected) in [
            ("live", "credential_file", "/data/local/echo/private/live.json"),
            ("codex", "home", "/data/local/echo/private/codex-home"),
            ("codex", "binary", "/data/local/echo/bin/codex-app-server"),
            ("codex", "ca_file", "/data/local/echo/bin/cacert.pem"),
            ("mcp", "state_dir", "/data/local/echo/private/portos"),
            (
                "screen",
                "pairing_token_file",
                "/data/local/echo/private/screen-pairing.txt",
            ),
            ("audit", "log_dir", "/data/local/echo/private/audit"),
            ("home", "dir", "/data/local/echo/home"),
        ] {
            assert_eq!(config[section][key].as_str(), Some(expected), "{leaf}: {section}.{key}");
        }
        assert_eq!(fs::read(legacy.join(leaf))?, CONFIG.as_bytes());
    }
    report("F07: live, last-good and snapshot installer paths migrated; all three source configurations unchanged")
}

#[tokio::test]
#[ignore = "requires the prebuilt Linux echo-bridge transaction test executable"]
async fn t3_c1_install_native_transaction_reclaims_active_caches() -> Test {
    let executable = driver()?;
    let (root, mut options) = quickstart_fixture()?;
    seed_native_fork(&root, &executable, 1_363_148)?;
    install(&root, &mut options).await?;
    let active = root.0.join(A2);
    let config = fs::read(active.join("private/bridge.toml"))?;
    for leaf in DISPOSABLE {
        write(&active.join(leaf), b"cache")?;
    }
    for (leaf, bytes) in RETAINED {
        write(&active.join(leaf), bytes)?;
    }
    fs::remove_file(root.0.join("ledger"))?;
    options.from_dir = Some(root.0.join("bundle"));
    options.reclaim_caches = crate::cli::ReclaimCaches::Requested;
    let _service = ready(&root)?;
    let messages = run_setup(&root, &options).await?;
    let totals = "Reclaimed caches: codex-home/logs_*.sqlite 15 bytes, bridge.log rotations 10 bytes, bridge.trace rotations 10 bytes, codex-home/.tmp 5 bytes, codex-home/cache 5 bytes.";
    assert_eq!(messages.iter().filter(|message| message.as_str() == totals).count(), 1);
    for leaf in DISPOSABLE {
        assert!(!active.join(leaf).exists(), "{leaf}");
    }
    for (leaf, bytes) in RETAINED {
        assert_eq!(fs::read(active.join(leaf))?, bytes, "{leaf}");
    }
    assert_eq!(fs::read(active.join("private/bridge.toml"))?, config);
    let ledger = fs::read_to_string(root.0.join("ledger"))?;
    let probes: Vec<_> = ledger
        .match_indices("--device install-free")
        .map(|(index, _)| index)
        .collect();
    let reclaim = ledger.find("--host reclaim-caches").ok_or("missing guarded reclaim")?;
    let startup = ledger.find("--host startup").ok_or("missing resumed startup")?;
    assert_eq!(probes.len(), 2);
    assert!(probes[0] < reclaim && reclaim < probes[1] && probes[1] < startup);
    assert!(!ledger.contains("--receive-stage") && !ledger.contains("install --magiskpolicy"));
    assert_eq!(fs::read(root.0.join("boot-count"))?, b"1");
    assert!(!active.join("private/run/stop").exists());
    report(
        "F12 active: 9 exact removals, 45 bytes; 9 retained byte matches; two probes; resumed with 0 new stages or reboots",
    )
}

fn private_entries(path: &Path) -> Test<(usize, usize)> {
    let mut counts = (0, 0);
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            let (files, links) = private_entries(&entry.path())?;
            counts.0 += files;
            counts.1 += links;
        } else {
            counts.0 += usize::from(kind.is_file());
            counts.1 += usize::from(kind.is_symlink());
        }
    }
    Ok(counts)
}

#[tokio::test]
#[ignore = "requires the prebuilt Linux echo-bridge transaction test executable"]
async fn t3_c1_install_native_transaction_prunes_codex_tmp_aliases() -> Test {
    let executable = driver()?;
    let markers = candidate_markers(&executable, &CAPABILITIES[..2])?;
    for (fork_hook, lookalike, historical) in [
        (false, false, false),
        (false, true, false),
        (true, false, false),
        (true, false, true),
    ] {
        let (root, mut options) = quickstart_fixture()?;
        native_fixture::make_native_with(&root, &markers)?;
        seed_device(&root, &executable)?;
        seed_fork(&root, 1_022_200)?;
        // Exercise private copy with retained fork data both without a hook
        // and with the hook that also requires a handback preimage.
        if !fork_hook {
            fs::remove_file(root.0.join("fork-fixture"))?;
            fs::remove_file(root.0.join("system/etc/init/hassmic.rc"))?;
        }
        let source = root.0.join(FORK).join("private");
        let destination = root.0.join(A2).join("private");
        fs::create_dir(source.join("run"))?;
        fifo(&source.join("run/stdin"))?;
        codex_tmp::seed_tmp(&source, !historical)?;
        let mut retained: Vec<(&str, &[u8])> = vec![("codex-home/auth.json", AUTH), ("screen-pairing.txt", PAIRING)];
        if lookalike {
            retained.push(("codex-home/credentials/tmp/retained", b"retained"));
        }
        for (name, bytes) in &retained {
            write(&source.join(name), bytes)?;
        }
        let before = private_entries(&source)?;
        assert_eq!(before, (retained.len() + 1, if historical { 0 } else { 3 }));
        install(&root, &mut options).await?;
        for (name, bytes) in &retained {
            assert_eq!(fs::read(source.join(name))?, *bytes);
            assert_eq!(fs::read(destination.join(name))?, *bytes);
        }
        let after = private_entries(&destination)?;
        assert_eq!(after, (retained.len() + 1, 0)); // Includes generated bridge.toml.
        assert_eq!(private_entries(&source)?, before);
        codex_tmp::assert_scratch(&source.join(TMP), !historical)?;
        assert_absent(&destination.join(TMP));
        assert!(source.join("run/stdin").exists());
        assert_absent(&destination.join("run/stdin"));
        let ledger = fs::read_to_string(root.0.join("ledger"))?;
        assert_eq!(ledger.matches("--device install-capacity a2").count(), 1);
        assert!(!ledger.contains("strict-tmp"));
        writeln!(
            std::io::stdout(),
            "native fork_hook={fork_hook} lookalike={lookalike}: private files/links {before:?} -> {after:?}, {} retained file matches, 0 tmp entries, 1 capacity request, source unchanged",
            retained.len()
        )?;
        if fork_hook {
            handback::run(&root, &mut options, historical).await?;
        }
    }
    Ok(())
}

fn candidate_markers(executable: &Path, scopes: &[&[u8]]) -> Test<Vec<u8>> {
    let image = fs::read(executable)?;
    let mut markers = Vec::new();
    for marker in scopes {
        let bytes = image.windows(marker.len()).find(|part| *part == *marker);
        markers.extend_from_slice(bytes.ok_or("driver capability was not linked")?);
    }
    Ok(markers)
}

fn assert_absent(path: &Path) {
    let error = fs::symlink_metadata(path).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
}

async fn refusal(options: &Options, expected: &'static str) {
    let result = install_with_policy(
        options,
        |_| unreachable!("refusal before prompts"),
        || unreachable!("refusal before wake"),
        |_| Ok(()),
        &crate::Cancellation::default(),
        async { policy::tests::fixture(true, true) },
    )
    .await;
    assert_eq!(result, Err(Failure(expected)));
}

#[tokio::test]
#[ignore = "requires the prebuilt Linux echo-bridge transaction test executable"]
async fn t3_c1_install_native_transaction_independently_refuses_unsafe_carry() -> Test {
    let executable = driver()?;
    let unmanaged = "codex-home-api-key/tmp/alias";
    for fault in LINK_PATHS.into_iter().chain([unmanaged]) {
        let error = if fault.is_empty() {
            "open install directory"
        } else {
            "open install file"
        };
        let (root, options) = fixture(&[])?;
        seed_native_fork(&root, &executable, 1_022_200)?;
        // The synthetic capacity reply admits this attempt so the real native
        // transaction has to make its own decision about the unsafe tree.
        fs::remove_file(root.0.join("free-kib"))?;
        let private = root.0.join(FORK).join("private");
        codex_tmp::seed_tmp(&private, true)?;
        codex_tmp::seed_api_home(&private, fault != unmanaged, true)?;
        if fault == unmanaged {
            fs::remove_file(private.join(API_MARKER))?;
        }
        let (link, target, sentinel) = codex_tmp::inject_link(&private, fault)?;
        assert_native_carry_failure(&root, &options, error).await?;
        assert_eq!(fs::read(sentinel)?, AUTH);
        assert_eq!(fs::read_link(link)?, target);
        report(&format!(
            "native {fault:?}: a2_install_failed ({error}), 0 trees and 0 boots, link and target unchanged"
        ))?;
    }
    let (root, options) = fixture(&[])?;
    seed_native_fork(&root, &executable, 1_022_200)?;
    fs::remove_file(root.0.join("free-kib"))?;
    let peer = handback::replace_lab_peer(&root)?;
    assert_native_carry_failure(&root, &options, "unverified legacy lab residue").await?;
    assert_eq!(fs::read(peer)?, b"replacement");
    report("replacement refused by native carry, published private trees=0, synthetic boots=0")
}

#[tokio::test]
#[ignore = "requires the prebuilt Linux echo-bridge transaction test executable"]
async fn t3_c1_install_native_transaction_reclaims_tmp_links_after_park() -> Test {
    let executable = driver()?;
    let (root, mut options) = quickstart_fixture()?;
    seed_native_fork(&root, &executable, 1_363_148)?;
    install(&root, &mut options).await?;
    let private = root.0.join(A2).join("private");
    codex_tmp::seed_tmp(&private, true)?;
    write(&private.join("codex-home/auth.json"), AUTH)?;
    write(&private.join("retained"), b"sentinel")?;
    symlink(private.join("retained"), private.join(TMP).join("link-to-retained"))?;
    assert_eq!(private_entries(&private.join(TMP))?, (1, 4));
    options.from_dir = Some(root.0.join("bundle"));
    options.reclaim_caches = crate::cli::ReclaimCaches::Requested;
    fs::remove_file(root.0.join("ledger"))?;
    let _service = ready(&root)?;
    let messages = run_setup(&root, &options).await?;
    let totals = "Reclaimed caches: codex-home/.tmp 11 bytes.";
    assert_eq!(messages.iter().filter(|message| message.as_str() == totals).count(), 1);
    assert!(fs::symlink_metadata(private.join(TMP)).is_err());
    assert_eq!(fs::read(private.join("codex-home/auth.json"))?, AUTH);
    assert_eq!(fs::read(private.join("retained"))?, b"sentinel");
    let ledger = fs::read_to_string(root.0.join("ledger"))?;
    let (first, rest) = ledger
        .split_once("--device install-free")
        .ok_or("missing first probe")?;
    let (between, last) = rest.split_once("--device install-free").ok_or("missing second probe")?;
    assert!(!first.contains("--host reclaim-caches") && between.contains("--host reclaim-caches"));
    assert!(last.contains("--host startup"));
    assert!(!ledger.contains("--receive-stage") && !ledger.contains("install --magiskpolicy"));
    assert!(!private.join("run/stop").exists());
    report(
        "native tmp: 4 links and 1 file removed, 11 bytes, sentinel and auth match, free/parked reclaim/free/startup",
    )
}

#[tokio::test]
#[ignore = "requires the prebuilt Linux echo-bridge transaction test executable"]
async fn t3_c1_install_native_transaction_refuses_unsafe_reclaim_before_any_unlink() -> Test {
    let executable = driver()?;
    for fault in ["codex-home/tmp", "codex-home/cache/linked"] {
        let (root, mut options) = quickstart_fixture()?;
        seed_native_fork(&root, &executable, 1_363_148)?;
        install(&root, &mut options).await?;
        let private = root.0.join(A2).join("private");
        let sentinel = private.join("retained");
        let link = private.join(fault);
        write(&sentinel, b"sentinel")?;
        let earlier = private.join("codex-home/.tmp/stale");
        write(&earlier, b"earlier cache")?;
        fs::create_dir_all(link.parent().ok_or("link parent")?)?;
        symlink(&sentinel, &link)?;
        fs::remove_file(root.0.join("ledger"))?;
        options.from_dir = Some(root.0.join("bundle"));
        options.reclaim_caches = crate::cli::ReclaimCaches::Requested;
        refusal(&options, "reclaim_failed").await;
        assert_eq!(
            fs::read_to_string(root.0.join("transaction-error"))?,
            "unsafe cache entry"
        );
        assert_eq!(fs::read(&earlier)?, b"earlier cache");
        assert_eq!(fs::read(&sentinel)?, b"sentinel");
        assert_eq!(fs::read_link(link)?, sentinel);
        assert_eq!(fs::read(root.0.join("boot-count"))?, b"1");
        let ledger = fs::read_to_string(root.0.join("ledger"))?;
        assert!(!ledger.contains("--receive-stage") && !ledger.contains("install --magiskpolicy"));
        report(&format!("{fault}: reclaim_failed, 0 unlinks/stages, bytes match"))?;
    }
    Ok(())
}

async fn rollback(root: &Scratch, options: &Options) -> Test {
    let transaction_error = root.0.join("transaction-error");
    if transaction_error.is_file() {
        fs::remove_file(&transaction_error)?;
    }
    assert_eq!(
        crate::lifecycle::execute(options).await,
        Ok(serde_json::json!({"type":"result", "command":"rollback", "ok":true})),
        "{:?}",
        fs::read_to_string(transaction_error)
    );
    assert_eq!(fs::read(root.0.join("boot-count"))?, b"2");
    Ok(())
}

async fn refuse_handback(root: &Scratch, options: &Options, reason: &[u8]) -> Test {
    assert_eq!(
        crate::lifecycle::execute(options).await,
        Err(Failure("rollback_failed"))
    );
    assert_eq!(fs::read(root.0.join("transaction-error"))?, reason);
    assert_eq!(fs::read(root.0.join("boot-count"))?, b"1");
    let reason = std::str::from_utf8(reason)?;
    report(&format!("handback refusal: {reason}, 0 rollback reboots"))
}

fn fifo(path: &Path) -> Test {
    assert!(
        std::process::Command::new("mkfifo")
            .args(["-m", "600"])
            .arg(path)
            .status()?
            .success()
    );
    Ok(())
}

async fn assert_native_carry_failure(root: &Scratch, options: &Options, error: &str) -> Test {
    refusal(options, "a2_install_failed").await;
    assert_eq!(fs::read_to_string(root.0.join("transaction-error"))?, error);
    assert_absent(&root.0.join(A2).join("private"));
    assert_eq!(fs::read(root.0.join("boot-count"))?, b"0");
    Ok(())
}
