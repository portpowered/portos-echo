use super::*;
use codex_tmp::{API_HOME, API_MEMO, LOOKALIKE, PRIMARY_MARKER, SCRATCH_BIN};
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};

pub(super) async fn run(root: &Scratch, options: &mut Options, historical: bool) -> Test {
    let source = root.0.join(FORK).join("private");
    let active = root.0.join(A2).join("private");
    let scratch = source.join(TMP).join(SCRATCH_BIN);
    options.command = "rollback".into();
    if historical {
        for file in [
            source.join("codex-home/auth.json"),
            source.join("screen-pairing.txt"),
            scratch.clone(),
        ] {
            fs::set_permissions(file, fs::Permissions::from_mode(0o600))?;
        }
        // Full private-tree preimage from before disposable scratch exclusion.
        write_fork_receipt(root, "995c3eed5b7b33f6ea6951c8ddd987adc9605c650d079afc2a4530e0d159906b")?;
        refuse_changed_fork_file(root, options, &scratch).await?;
    } else {
        fs::write(&scratch, b"changed scratch")?;
        let sentinel = active.join("codex-home/auth.json");
        let link = active.join(TMP);
        symlink(&sentinel, &link)?;
        refuse_handback(root, options, b"open install file").await?;
        assert_eq!(fs::read(&sentinel)?, AUTH);
        assert_eq!(fs::read_link(&link)?, sentinel);
        fs::remove_file(link)?;
    }
    codex_tmp::seed_tmp(&active, true)?;
    fs::write(active.join("codex-home/auth.json"), b"updated")?;
    rollback(root, options).await?;
    assert_eq!(fs::read(source.join("codex-home/auth.json"))?, b"updated");
    assert_eq!(fs::read(source.join("screen-pairing.txt"))?, PAIRING);
    assert_eq!(private_entries(&source)?, (2, 0));
    assert!(!source.join(TMP).exists());
    println!(
        "handback historical={historical}: 2 retained byte matches, 0 tmp entries, 2 synthetic boots including install"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires the prebuilt Linux echo-bridge transaction test executable"]
async fn t3_c1_install_native_transaction_hands_back_managed_api_home() -> Test {
    let executable = driver()?;
    let markers = candidate_markers(&executable, &CAPABILITIES)?;
    for (with_auth, managed) in [(true, true), (false, true), (false, false)] {
        let (root, mut options) = dual_fixture(&executable, &markers)?;
        let source = root.0.join(FORK).join("private");
        let active = root.0.join(A2).join("private");
        codex_tmp::seed_api_home(&source, managed, with_auth)?;
        if with_auth {
            codex_tmp::set_api_home_setgid(&source)?;
            println!("Native mode-2700 API-key home fixture");
            install_api_mode(&root, &mut options).await?;
        } else {
            if !managed {
                fs::remove_file(source.join(API_MARKER))?;
            }
            write(&source.join(LOOKALIKE), b"retained")?;
            codex_tmp::assert_frame(
                &codex_tmp::probe(&root.0, &["a2"])?,
                1_022_200,
                if managed { 93 } else { 94 },
                [true, managed],
            )?;
            install(&root, &mut options).await?;
        }
        assert_active_copy(&root, &source, &active, with_auth, managed)?;
        options.command = "rollback".into();
        if with_auth {
            assert_dual_refusals(&root, &options, &source, &active).await?;
        }
        if managed {
            for tmp in [TMP, API_TMP] {
                fs::write(source.join(tmp).join(SCRATCH_BIN), b"changed source scratch")?;
            }
            codex_tmp::seed_api_home(&active, true, with_auth)?;
            if with_auth {
                codex_tmp::set_api_home_setgid(&active)?;
            }
        }
        codex_tmp::seed_tmp(&active, true)?;
        fs::write(active.join(API_MEMO), b"updated memo")?;
        fs::write(active.join("codex-home/auth.json"), b"updated")?;
        rollback(&root, &options).await?;
        assert_private(&source, managed, with_auth, b"updated", b"updated memo")?;
        if !with_auth {
            assert_eq!(fs::read(source.join(LOOKALIKE))?, b"retained");
        }
        println!("handback managed={managed}, api_auth={with_auth}: retained bytes and scratch assertions passed");
    }
    Ok(())
}

fn dual_fixture(executable: &Path, markers: &[u8]) -> Test<(Scratch, Options)> {
    let (root, options) = quickstart_fixture()?;
    native_fixture::make_native_with(&root, markers)?;
    seed_device(&root, executable)?;
    seed_fork(&root, 1_022_200)?;
    let private = root.0.join(FORK).join("private");
    codex_tmp::seed_tmp(&private, true)?;
    for (leaf, bytes) in [
        ("codex-home/auth.json", AUTH),
        ("screen-pairing.txt", PAIRING),
        (PRIMARY_MARKER, b""),
    ] {
        fs::write(private.join(leaf), bytes)?;
    }
    Ok((root, options))
}

async fn install_api_mode(root: &Scratch, options: &mut Options) -> Test {
    let _service = ready(root)?;
    let config = CONFIG.replace("mode = \"chatgpt\"", "mode = \"api_key\"");
    fs::write(root.0.join(FORK).join("private/bridge.toml"), &config)?;
    let projection = root.0.join("setup-config");
    let setup = fs::read_to_string(&projection)?.replace("mode = \"chatgpt\"", "mode = \"api_key\"");
    fs::write(projection, setup)?;
    codex_tmp::assert_frame(
        &codex_tmp::probe(&root.0, &["a2"])?,
        1_022_200,
        93 + config.len() as u64,
        [true, true],
    )?;
    fs::write(
        root.0.join("api-key-status-reply"),
        b"echo-install: api-key-status completed\n",
    )?;
    let server = serve_release(options, bundle_archive(root, None)?).await?;
    let actual = install_with_policy(
        options,
        |_| unreachable!("the synthetic API-key account and Port OS are ready"),
        || Err(Failure("legacy_wake")),
        |_| Ok(()),
        &crate::Cancellation::default(),
        async { policy::tests::fixture(true, true) },
    )
    .await;
    server.await??;
    assert_eq!(
        actual,
        Ok("0.2.0".into()),
        "{:?}",
        fs::read_to_string(root.0.join("transaction-error"))
    );
    let ledger = fs::read_to_string(root.0.join("ledger"))?;
    assert_eq!(ledger.matches("--host api-key-status").count(), 1);
    assert!(!ledger.contains("--host ensure-signin"));
    Ok(())
}

#[tokio::test]
#[ignore = "requires the prebuilt Linux echo-bridge transaction test executable"]
async fn t3_c1_install_native_transaction_retains_unmanaged_api_tmp_after_mode_normalization() -> Test {
    let executable = driver()?;
    let markers = candidate_markers(&executable, &CAPABILITIES)?;
    let (root, mut options) = dual_fixture(&executable, &markers)?;
    let source = root.0.join(FORK).join("private");
    let active = root.0.join(A2).join("private");
    codex_tmp::seed_api_home(&source, false, false)?;
    fs::set_permissions(source.join(API_HOME), fs::Permissions::from_mode(0o755))?;
    install(&root, &mut options).await?;
    assert_eq!(fs::metadata(active.join(API_HOME))?.permissions().mode() & 0o777, 0o700);
    codex_tmp::assert_scratch(&active.join(API_TMP), false)?;
    options.command = "rollback".into();
    rollback(&root, &options).await?;
    codex_tmp::assert_api_state(&source, b"memo", false)?;
    codex_tmp::assert_scratch(&source.join(API_TMP), false)?;
    println!("unmanaged sibling regular tmp bytes survived takeover and handback after mode normalization");
    Ok(())
}

fn assert_active_copy(root: &Scratch, source: &Path, active: &Path, with_auth: bool, managed: bool) -> Test {
    for private in [source, active] {
        assert_primary(private, AUTH)?;
        if !with_auth {
            assert_eq!(fs::read(private.join(LOOKALIKE))?, b"retained");
        }
    }
    assert_api(source, managed, with_auth, b"memo")?;
    assert_private(active, managed, with_auth, AUTH, b"memo")?;
    codex_tmp::assert_scratch(&source.join(TMP), true)?;
    codex_tmp::assert_scratch(&source.join(API_TMP), managed)?;
    let ledger = fs::read_to_string(root.0.join("ledger"))?;
    let (before_stage, _) = ledger
        .split_once("--host-stage --no-reboot")
        .ok_or("native staging missing")?;
    assert!(before_stage.contains("--device install-capacity a2"));
    assert_eq!(ledger.matches("--device install-capacity a2").count(), 1);
    assert!(!ledger.contains("strict-"));
    assert_eq!(fs::read(root.0.join("boot-count"))?, b"1");
    println!("takeover managed={managed}, api_auth={with_auth}: retained bytes and scratch assertions passed");
    Ok(())
}

fn assert_primary(private: &Path, auth: &[u8]) -> Test {
    assert_eq!(fs::read(private.join("codex-home/auth.json"))?, auth);
    assert_eq!(fs::read(private.join("screen-pairing.txt"))?, PAIRING);
    assert_eq!(fs::read(private.join(PRIMARY_MARKER))?, b"");
    Ok(())
}

fn assert_api(private: &Path, managed: bool, with_auth: bool, memo: &[u8]) -> Test {
    if managed {
        codex_tmp::assert_api_state(private, memo, with_auth)?;
    } else {
        assert_absent(&private.join(API_MARKER));
        assert_absent(&private.join(codex_tmp::API_AUTH));
        assert_eq!(fs::read(private.join(API_MEMO))?, memo);
    }
    Ok(())
}

fn assert_private(private: &Path, managed: bool, with_auth: bool, auth: &[u8], memo: &[u8]) -> Test {
    assert_primary(private, auth)?;
    assert_api(private, managed, with_auth, memo)?;
    assert_absent(&private.join(TMP));
    if managed {
        assert_absent(&private.join(API_TMP));
    } else {
        codex_tmp::assert_scratch(&private.join(API_TMP), false)?;
    }
    Ok(())
}

async fn assert_dual_refusals(root: &Scratch, options: &Options, source: &Path, active: &Path) -> Test {
    let memo = source.join(API_MEMO);
    refuse_changed_fork_file(root, options, &memo).await?;
    let target = root.0.join("handback-link-target");
    fs::write(&target, b"retained target")?;
    for fault in [API_HOME, API_TMP, API_MEMO] {
        let link = active.join(fault);
        let spare = root.0.join("displaced");
        let moved = link.exists();
        if moved {
            fs::rename(&link, &spare)?;
        }
        symlink(&target, &link)?;
        refuse_handback(root, options, b"open install file").await?;
        assert_eq!(fs::read_link(&link)?, target);
        assert_eq!(fs::read(&target)?, b"retained target");
        assert_primary(source, AUTH)?;
        codex_tmp::assert_api_state(source, b"memo", true)?;
        fs::remove_file(&link)?;
        if moved {
            fs::rename(spare, &link)?;
        }
        println!("active {fault}: original publication, link and target unchanged");
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires the prebuilt Linux echo-bridge transaction test executable"]
async fn t3_c1_install_native_transaction_preserves_historical_primary_preimage() -> Test {
    let executable = driver()?;
    let markers = candidate_markers(&executable, &CAPABILITIES)?;
    let (root, mut options) = dual_fixture(&executable, &markers)?;
    let source = root.0.join(FORK).join("private");
    let active = root.0.join(A2).join("private");
    codex_tmp::seed_api_home(&source, false, false)?;
    let scratch = source.join(API_TMP).join(SCRATCH_BIN);
    for path in [
        source.join("codex-home/auth.json"),
        source.join("screen-pairing.txt"),
        source.join(PRIMARY_MARKER),
        source.join(API_MARKER),
        source.join(API_MEMO),
        scratch.clone(),
    ] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    install(&root, &mut options).await?;
    write_fork_receipt(
        &root,
        "b747aeb1277500666d74b22072c1c2d476a74f5d3002b283145eb23041cafcbc",
    )?;
    options.command = "rollback".into();
    refuse_changed_fork_file(&root, &options, &scratch).await?;
    codex_tmp::seed_tmp(&active, true)?;
    codex_tmp::seed_api_home(&active, true, false)?;
    rollback(&root, &options).await?;
    assert_private(&source, true, false, AUTH, b"memo")?;
    println!(
        "historical primary-only receipt: sibling scratch divergence refused, restored receipt handed back both homes, 0 tmp roots"
    );
    Ok(())
}

fn write_fork_receipt(root: &Scratch, private_digest: &str) -> Test {
    let home = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    write(
        &root.0.join(A2).join("bin/.install/fork-data"),
        format!("{private_digest}\n{home}\n").as_bytes(),
    )
}

const DIVERGED: &[u8] = b"legacy private or home data diverged; fork rollback refused";

async fn refuse_changed_fork_file(root: &Scratch, options: &Options, file: &Path) -> Test {
    let original = fs::read(file)?;
    fs::write(file, b"changed fork bytes")?;
    refuse_handback(root, options, DIVERGED).await?;
    assert_eq!(fs::read(file)?, b"changed fork bytes");
    fs::write(file, original)?;
    Ok(())
}

const LAB_MARKER: &[u8] = b"PORTOS_ECHO_A2_LAB_RESIDUE_V1";
const OWNER: &str = "bridge.toml.lab-owner";
const PAIRS: [(&str, &str, &[u8]); 6] = [
    ("config", "bridge.toml", CONFIG.as_bytes()),
    ("1", "trace.jsonl", b"fork trace"),
    ("2", "lab-stdin", b""),
    ("3", "lab-holder.pid", b"4000000\n"),
    ("4", "lab-stdout.log", b"stdout"),
    ("5", "lab-stderr.log", b"stderr"),
];

fn seed_lab(root: &Scratch) -> Test<PathBuf> {
    let private = root.0.join(FORK).join("private");
    let owner = private.join(OWNER);
    fs::create_dir(&owner)?;
    fs::set_permissions(&owner, fs::Permissions::from_mode(0o700))?;
    for (work, name, bytes) in PAIRS {
        let entry = owner.join(work);
        if name == "lab-stdin" {
            fifo(&entry)?;
        } else {
            fs::write(&entry, bytes)?;
            fs::set_permissions(&entry, fs::Permissions::from_mode(0o600))?;
        }
        fs::hard_link(entry, private.join(name))?;
    }
    fs::create_dir_all(root.0.join("proc/1/fd"))?;
    let proc = root.0.join("proc/1");
    fs::write(proc.join("stat"), b"1 (init) S\n")?;
    fs::write(proc.join("comm"), b"init\n")?;
    Ok(private)
}

pub(super) fn replace_lab_peer(root: &Scratch) -> Test<PathBuf> {
    let private = seed_lab(root)?;
    let peer = private.join("lab-stderr.log");
    fs::remove_file(&peer)?;
    fs::write(&peer, b"replacement")?;
    assert_eq!(fs::read(private.join(OWNER).join("5"))?, b"stderr");
    Ok(peer)
}

fn inode(path: &Path) -> Test<(u64, u64)> {
    let meta = fs::symlink_metadata(path)?;
    Ok((meta.dev(), meta.ino()))
}

fn source_pairs(private: &Path) -> Test<Vec<(u64, u64)>> {
    let mut identities = Vec::new();
    for (member, peer, bytes) in PAIRS {
        let path = private.join(peer);
        let identity = inode(&path)?;
        assert_eq!(inode(&private.join(OWNER).join(member))?, identity);
        if peer != "lab-stdin" {
            assert_eq!(fs::read(&path)?, bytes);
        }
        identities.push(identity);
    }
    Ok(identities)
}

fn lab_frame(root: &Scratch, stopped: bool, bytes: usize) -> Test {
    let mut output = disk_preflight::observe_lab_fixture(&root.0, "setup_install_capacity", &["a2"])?;
    let frame = String::from_utf8(output.stdout)?;
    assert_eq!(frame.matches("lab_residue=stopped\n").count(), usize::from(stopped));
    output.stdout = frame.replace("lab_residue=stopped\n", "").into_bytes();
    print!("{frame}");
    codex_tmp::assert_frame(&output, 1_022_200, bytes as u64, [true, false]).map_err(Into::into)
}

#[tokio::test]
#[ignore = "requires the prebuilt Linux echo-bridge transaction test executable"]
async fn t3_c1_install_native_transaction_carries_and_recovers_lab_residue() -> Test {
    let executable = driver()?;
    let markers = candidate_markers(&executable, &[CAPABILITIES[0], CAPABILITIES[1], LAB_MARKER])?;
    for survivor in [None, Some(""), Some("lab-stdin"), Some("bridge.toml.lab-owner/2")] {
        let hook = survivor.is_some();
        let survivor = survivor.filter(|leaf| !leaf.is_empty());
        let (root, mut options) = dual_fixture(&executable, &markers)?;
        let private = seed_lab(&root)?;
        if !hook {
            fs::remove_file(root.0.join("fork-fixture"))?;
            fs::remove_file(root.0.join("system/etc/init/hassmic.rc"))?;
        } else if survivor.is_none() {
            write(&private.join("launch.sh"), b"original launcher")?;
            fs::set_permissions(private.join("launch.sh"), fs::Permissions::from_mode(0o700))?;
        }
        let before = source_pairs(&private)?;
        let stopped = match survivor {
            Some(leaf) => quarantine(&root, &mut options, &private, leaf).await?,
            None => true,
        };
        let bytes = AUTH.len() + PAIRING.len() + usize::from(stopped) * (CONFIG.len() + b"fork trace".len());
        lab_frame(
            &root,
            stopped,
            bytes + usize::from(hook && survivor.is_none()) * b"original launcher".len(),
        )?;
        install(&root, &mut options).await?;
        let active = root.0.join(A2).join("private");
        assert_primary(&active, AUTH)?;
        for leaf in [OWNER, TMP]
            .into_iter()
            .chain(PAIRS[2..].iter().map(|(_, leaf, _)| *leaf))
        {
            assert_absent(&active.join(leaf));
        }
        if stopped {
            assert_eq!(fs::read(active.join("trace.jsonl"))?, b"fork trace");
            let trace = fs::symlink_metadata(active.join("trace.jsonl"))?;
            assert_eq!((trace.nlink(), trace.mode() & 0o777), (1, 0o600));
            assert!(fs::read_to_string(active.join("bridge.toml"))?.contains("/data/local/echo/private/codex-home"));
        }
        if survivor.is_none() {
            assert_eq!(source_pairs(&private)?, before);
        }
        println!("install ok=true, hook={hook}, recovery={survivor:?}, retained bytes match, synthetic boots=1");
        if hook && survivor.is_none() {
            rollback_lab(&root, &mut options, &private, &active).await?;
        }
    }
    Ok(())
}

async fn quarantine(root: &Scratch, options: &mut Options, private: &Path, leaf: &str) -> Test<bool> {
    let full = leaf == "lab-stdin";
    fs::remove_file(private.join(if full { "bridge.toml.lab-owner/2" } else { "lab-stdin" }))?;
    if !full {
        for (member, peer, _) in PAIRS.into_iter().filter(|(member, _, _)| *member != "2") {
            fs::remove_file(private.join(peer))?;
            fs::remove_file(private.join(OWNER).join(member))?;
        }
    }
    options.from_dir = Some(root.0.join("bundle"));
    refusal(options, "a2_lab_residue_unverified").await;
    assert_absent(&root.0.join(A2).join("private"));
    assert_eq!(fs::read(root.0.join("boot-count"))?, b"0");
    fs::remove_file(root.0.join("ledger"))?;
    options.from_dir = None;
    let (device, number) = inode(&private.join(leaf))?;
    let args = [leaf, &format!("{device}:{number}")];
    let output = disk_preflight::observe_lab_fixture(&root.0, "setup_recover_lab_fifo", &args)?;
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_absent(&private.join(leaf));
    let quarantine = root.0.join("data/local/.echo-lab-quarantine");
    let fifo = quarantine.join("lab-stdin");
    assert_eq!(inode(&fifo)?, (device, number));
    assert!(fs::symlink_metadata(fifo)?.file_type().is_fifo());
    if !full {
        assert!(quarantine.join(OWNER).is_dir());
    }
    println!("{leaf}: ordinary admission refused, quarantined FIFO inode matches");
    Ok(full)
}

async fn rollback_lab(root: &Scratch, options: &mut Options, private: &Path, active: &Path) -> Test {
    options.command = "rollback".into();
    refuse_changed_fork_file(root, options, &private.join("trace.jsonl")).await?;
    let peer = private.join("lab-stdout.log");
    let witness = private.join(OWNER).join("4");
    let backup = root.0.join("original-stdout");
    fs::rename(&peer, &backup)?;
    fs::remove_file(&witness)?;
    write(&peer, b"stdout")?;
    fs::set_permissions(&peer, fs::Permissions::from_mode(0o600))?;
    fs::hard_link(&peer, &witness)?;
    refuse_handback(root, options, DIVERGED).await?;
    fs::remove_file(&witness)?;
    fs::rename(backup, &peer)?;
    fs::hard_link(&peer, &witness)?;
    fs::write(active.join("trace.jsonl"), b"latest trace")?;
    fs::write(active.join("codex-home/auth.json"), b"latest auth")?;
    fs::write(root.0.join(A2).join("home/notes"), b"latest home")?;
    rollback(root, options).await?;
    assert_primary(private, b"latest auth")?;
    for (leaf, bytes) in [
        ("bridge.toml", CONFIG.as_bytes()),
        ("launch.sh", b"original launcher"),
        ("trace.jsonl", b"latest trace"),
    ] {
        assert_eq!(fs::read(private.join(leaf))?, bytes);
    }
    assert_eq!(fs::symlink_metadata(private.join("launch.sh"))?.mode() & 0o777, 0o700);
    assert_eq!(fs::read(root.0.join(FORK).join("home/notes"))?, b"latest home");
    assert_absent(&private.join(OWNER));
    assert_absent(&private.join("lab-stdin"));
    println!("rollback ok=true, retained byte matches=6, synthetic boots=2");
    Ok(())
}
