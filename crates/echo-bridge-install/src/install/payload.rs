use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs::File,
    io::Read,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};

use echo_boot::{Digest, Result, layout};
use serde::Deserialize;

use super::files::{self, CORE, Files, ROOT, read_at, read_text, source_dir};

const LEGACY: &str = "/data/local/echo-bridge";
const CONFIG_LIMIT: u64 = 1024 * 1024;
const CANDIDATE: &str = "bin/echo-bridge";
const DEFAULT_CONFIG: &str = "examples/bridge.echo.toml";
const HOST_CONFIG: &str = ".host-config";
pub(super) const MANIFEST_LIMIT: u64 = 1024 * 1024;
pub(super) const PAIRING: &str = "screen-pairing.txt";
pub(super) const ASSETS: [(&str, &str, u32); 2] = [
    ("bin/cacert.pem", "cacert.pem", 0o644),
    ("apk/echo-screen.apk", layout::SCREEN_APK, 0o644),
];
/// Shared assets that earlier releases installed and no release ships now. A
/// retained previous slot may still run with one, so update and rollback leave
/// it in place; a fresh install treats it as foreign ownership and uninstall
/// removes it.
pub(super) const RETIRED_ASSETS: [&str; 1] = ["codex-app-server"];

#[derive(Deserialize)]
struct Manifest {
    format: u32,
    version: String,
    files: BTreeMap<String, String>,
    components: Option<Components>,
}

#[derive(Deserialize)]
struct Components {
    echo_screen: Screen,
}

#[derive(Deserialize)]
struct Screen {
    sha256: Option<String>,
}

pub(super) struct Release {
    pub version: String,
    pub native: bool,
    stage: PathBuf,
}

impl Release {
    pub(super) fn verify(files: &Files<'_>, stage: &Path, next: &Path) -> Result<Self> {
        let manifest = read_text(files.trusted_file(&stage.join("MANIFEST"))?, MANIFEST_LIMIT)?;
        let manifest: Manifest = serde_json::from_str(&manifest).map_err(|_| "invalid install manifest")?;
        if !matches!(manifest.format, 1 | 2) || !valid_version(&manifest.version) {
            return Err("invalid install manifest");
        }
        let native = manifest.format == 2;
        if native {
            verify_embedded(files, next, &manifest)?;
        }
        let release = Self {
            version: manifest.version,
            native,
            stage: stage.to_path_buf(),
        };
        verify_members(files, stage, next, release.assets(), &manifest.files)?;
        Ok(release)
    }

    pub(super) fn assets(&self) -> &[(&str, &str, u32)] {
        if self.native { &ASSETS[..1] } else { &ASSETS }
    }

    /// Every runtime file name in `bin/` a release of any age may own.
    pub(super) fn owned_names() -> impl Iterator<Item = &'static str> {
        ASSETS.iter().map(|(_, name, _)| *name).chain(RETIRED_ASSETS)
    }

    pub(super) fn prepare_slots(&self, files: &Files<'_>, work: &Path, next: &Path) -> Result<()> {
        for &(source, name, mode) in self.assets() {
            files.copy(
                files.trusted_file(&self.stage.join(source))?,
                &work.join(name),
                ROOT,
                mode,
            )?;
        }
        // `bin/boot` is the same file as the release, not a copy
        // (`layout::RELEASE_LINKS`). `next` is already root-owned 0755.
        files.trusted_file(next)?;
        std::fs::hard_link(next, work.join(layout::BOOT)).map_err(|_| "link boot release")
    }

    pub(super) fn default_config(&self, files: &Files<'_>) -> Result<String> {
        read_text(files.trusted_file(&self.stage.join(DEFAULT_CONFIG))?, CONFIG_LIMIT)
    }
}

fn verify_embedded(files: &Files<'_>, candidate: &Path, manifest: &Manifest) -> Result<()> {
    use sha2::{Digest as _, Sha256};
    if manifest
        .files
        .keys()
        .any(|name| name.starts_with("apk/") || name.starts_with("scripts/"))
    {
        return Err("mixed native and legacy install manifest");
    }
    let expected = manifest
        .components
        .as_ref()
        .and_then(|value| value.echo_screen.sha256.as_deref())
        .ok_or("missing screen APK digest")?;
    let apk = crate::screen_apk::selected(files.trusted_file(candidate)?)?.ok_or("missing embedded screen APK")?;
    if files::hex_digest(&Sha256::digest(&apk))? != expected {
        return Err("embedded screen APK digest mismatch");
    }
    Ok(())
}

fn verify_members(
    files: &Files<'_>,
    stage: &Path,
    next: &Path,
    assets: &[(&str, &str, u32)],
    hashes: &BTreeMap<String, String>,
) -> Result<()> {
    if RETIRED_ASSETS
        .iter()
        .any(|name| hashes.contains_key(&format!("bin/{name}")))
    {
        return Err("install manifest lists a retired member");
    }
    for (name, path) in assets.iter().map(|(name, _, _)| (*name, stage.join(name))).chain([
        (DEFAULT_CONFIG, stage.join(DEFAULT_CONFIG)),
        (CANDIDATE, next.to_path_buf()),
    ]) {
        let expected = hashes.get(name).ok_or("install manifest member missing")?;
        Digest::parse(expected.clone())?;
        let file = files.trusted_file(&path)?;
        if file.metadata().map_err(|_| "inspect release member")?.len() == 0 || files::digest(file)? != *expected {
            return Err("install manifest checksum mismatch");
        }
    }
    let host_config = stage.join(HOST_CONFIG);
    if files::exists(&host_config)?
        && files
            .trusted_file(&host_config)?
            .metadata()
            .map_err(|_| "inspect staged host configuration")?
            .len()
            > CONFIG_LIMIT
    {
        return Err("staged host configuration exceeds limit");
    }
    if files
        .trusted_file(next)?
        .metadata()
        .map_err(|_| "inspect staged candidate")?
        .mode()
        & 0o7777
        != 0o755
    {
        return Err("invalid staged candidate permissions");
    }
    Ok(())
}

pub(super) fn valid_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 64
        && version.bytes().next().is_some_and(|byte| byte.is_ascii_digit())
        && version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-+".contains(&byte))
}

pub(super) fn prepare_private(files: &Files<'_>, release: &Release, work: &Path, target: &Path) -> Result<()> {
    if files::exists(target)? {
        return Ok(());
    }
    let private = work.join(layout::PRIVATE);
    files.directory(&private, CORE, 0o700)?;
    let source = legacy_dir(files, layout::PRIVATE)?;
    let mut residue = private_carry::LabResidue::default();
    if let Some(source) = &source {
        residue = private_carry::LabResidue::inspect(files, source)?;
        migrate_private(files, source, &private, &residue)?;
        migrate_saved_configs(files, &private, work, true)?;
    }
    let staged_config = release.stage.join(HOST_CONFIG);
    let config = match &source {
        Some(source) if present(source, Path::new(layout::CONFIG))? => {
            read_text(residue.read(source, Path::new(layout::CONFIG))?, CONFIG_LIMIT)?
        }
        _ if files::exists(&staged_config)? => read_text(files.trusted_file(&staged_config)?, CONFIG_LIMIT)?,
        _ => release.default_config(files)?,
    };
    let mut config = migrate_config(&config)?;
    if release.native {
        seed_pairing(files, &private)?;
        config = exec_table::with_exec(&config).unwrap_or(config);
    }
    files.write(&private.join(layout::CONFIG), config.as_bytes(), CORE, 0o600)?;
    if let Some(source) = &source {
        residue.unchanged(files, source)?;
    }
    files.directory(&private.join(layout::RUN), CORE, 0o700)
}

fn seed_pairing(files: &Files<'_>, private: &Path) -> Result<()> {
    use std::fmt::Write as _;
    let path = private.join(PAIRING);
    if files::exists(&path)? {
        return Ok(());
    }
    let mut bytes = [0; 32];
    File::open("/dev/urandom")
        .and_then(|mut entropy| entropy.read_exact(&mut bytes))
        .map_err(|_| "generate screen pairing")?;
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(encoded, "{byte:02x}").map_err(|_| "encode screen pairing")?;
    }
    let token = echo_contracts::secret::Secret::new(encoded);
    files.write(&path, token.expose().as_bytes(), CORE, 0o600)
}

pub(super) fn prepare_home(files: &Files<'_>, work: &Path, target: &Path) -> Result<()> {
    if files::exists(target)? {
        return check_home_dir(files, target).map(|_| ());
    }
    let prepared = work.join(layout::HOME);
    match legacy_dir(files, layout::HOME)? {
        Some(source) => files::copy_tree(files, &source, &prepared, CORE, 0o700, 32),
        None => files.directory(&prepared, CORE, 0o700),
    }
}

pub(super) fn legacy_dir(files: &Files<'_>, name: &str) -> Result<Option<File>> {
    let root = files.path(LEGACY);
    if !files::exists(&root)? {
        return Ok(None);
    }
    let legacy = files.protected(&root)?;
    Ok(if present(&legacy, Path::new(name))? {
        Some(check_private_dir(files, &root.join(name))?)
    } else {
        None
    })
}

pub(super) fn check_private_dir(files: &Files<'_>, path: &Path) -> Result<File> {
    check_core_dir(files, path, &[0o700])
}

/// The home may also be 0710: the exec role, in the core's group, traverses it
/// to the workspace it owns (ADR 0049).
pub(super) fn check_home_dir(files: &Files<'_>, path: &Path) -> Result<File> {
    check_core_dir(files, path, &[0o700, 0o710])
}

fn check_core_dir(files: &Files<'_>, path: &Path, modes: &[u32]) -> Result<File> {
    let dir = files::open_dir(path)?;
    let meta = dir.metadata().map_err(|_| "inspect private data")?;
    let expected_uid = if files.root_uid == 0 { CORE.0 } else { files.root_uid };
    if meta.uid() != expected_uid
        || (files.root_uid == 0 && meta.gid() != CORE.1)
        || !modes.contains(&files::mode(&meta))
    {
        return Err("unsafe private data directory");
    }
    Ok(dir)
}

pub(super) fn validate_retained_private(files: &Files<'_>, target: &Path) -> Result<()> {
    let private = check_private_dir(files, target)?;
    let config = read_text(read_at(&private, Path::new(layout::CONFIG))?, CONFIG_LIMIT)?;
    check_private_dir(files, &target.join(layout::RUN))?;
    let migrated = migrate_config(&config)?;
    let observed: toml::Table = config.parse().map_err(|_| "invalid install configuration")?;
    let expected: toml::Table = migrated.parse().map_err(|_| "invalid install configuration")?;
    if observed != expected {
        return Err("conflicting retained private configuration");
    }
    Ok(())
}

pub(super) fn validate_retained_home(files: &Files<'_>, target: &Path) -> Result<()> {
    check_home_dir(files, target).map(|_| ())
}

#[path = "payload/bundled_packs.rs"]
pub(super) mod bundled_packs;
#[path = "payload/exec_table.rs"]
pub(super) mod exec_table;
#[path = "payload/private_carry.rs"]
pub(super) mod private_carry;

fn retain_private_carry_capabilities() {
    // The host detects these bytes in the verified candidate, even after stripping.
    std::hint::black_box(b"PORTOS_ECHO_A2_PRIVATE_CARRY_FILTER_V1");
    std::hint::black_box(b"PORTOS_ECHO_A2_PRIVATE_CARRY_TMP_V2");
    std::hint::black_box(private_carry::API_TMP_CAPABILITY);
    std::hint::black_box(b"PORTOS_ECHO_A2_LAB_RESIDUE_V1");
}

fn migrate_private(files: &Files<'_>, source: &File, target: &Path, residue: &private_carry::LabResidue) -> Result<()> {
    retain_private_carry_capabilities();
    let entries = rustix::fs::Dir::read_from(source).map_err(|_| "read legacy private data")?;
    for entry in entries {
        let entry = entry.map_err(|_| "read legacy private entry")?;
        let name = entry.file_name().to_bytes();
        if matches!(
            name,
            b"." | b".." | b"bridge.toml" | b"run" | b"bridge.pid" | b"bridge.trace" | b"stop" | b"finished"
        ) {
            continue;
        }
        let name = Path::new(OsStr::from_bytes(name));
        if residue.skip(name) {
            continue;
        }
        let meta = rustix::fs::statat(source, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|_| "inspect legacy private entry")?;
        let kind = rustix::fs::FileType::from_raw_mode(meta.st_mode);
        if private_carry::disposable(name, kind) {
            continue;
        }
        let target = target.join(name);
        if kind == rustix::fs::FileType::Directory {
            let directory = source_dir(source, name)?;
            let primary = name == Path::new(private_carry::PRIMARY_HOME);
            let managed_api =
                name == Path::new(private_carry::API_HOME) && private_carry::managed_api_home(&directory)?;
            files::copy_tree_filtered(files, &directory, &target, CORE, 0o700, 32, |child, kind| {
                (primary && private_carry::disposable(&name.join(child), kind))
                    || (managed_api && private_carry::startup_tmp(child, kind))
            })?;
        } else {
            files.copy(residue.read(source, name)?, &target, CORE, 0o600)?;
        }
    }
    Ok(())
}

pub(super) fn migrate_saved_configs(files: &Files<'_>, private: &Path, work: &Path, forward: bool) -> Result<()> {
    for group in ["last-good", "snapshots"] {
        let directory = private.join(group);
        if !files::exists(&directory)? {
            continue;
        }
        for entry in std::fs::read_dir(directory).map_err(|_| "read migrated config sets")? {
            let entry = entry.map_err(|_| "read migrated config set")?;
            if entry.file_name().as_bytes().starts_with(b".")
                || !entry.file_type().map_err(|_| "inspect migrated config set")?.is_dir()
            {
                continue;
            }
            let config = entry.path().join(layout::CONFIG);
            if files::exists(&config)? {
                let source = read_at(&files::open_dir(&entry.path())?, Path::new(layout::CONFIG))?;
                let (from, to) = if forward {
                    (LEGACY, layout::ROOT)
                } else {
                    (layout::ROOT, LEGACY)
                };
                let migrated = map_config(&read_text(source, CONFIG_LIMIT)?, from, to)?;
                let staged = work.join("saved-config");
                files.write(&staged, migrated.as_bytes(), CORE, 0o600)?;
                files::rename(&staged, &config)?;
            }
        }
    }
    Ok(())
}

fn present(dir: &File, name: &Path) -> Result<bool> {
    match rustix::fs::statat(dir, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => Ok(true),
        Err(rustix::io::Errno::NOENT) => Ok(false),
        Err(_) => Err("inspect legacy data path"),
    }
}

pub(super) fn migrate_config(source: &str) -> Result<String> {
    map_config(source, LEGACY, layout::ROOT)
}

fn map_config(source: &str, from: &str, to: &str) -> Result<String> {
    let mut table: toml::Table = source.parse().map_err(|_| "invalid install configuration")?;
    for (section, key, path) in [
        ("live", "credential_file", "private/live.json"),
        ("codex", "home", "private/codex-home"),
        ("codex", "binary", "bin/codex-app-server"),
        ("codex", "ca_file", "bin/cacert.pem"),
        ("mcp", "state_dir", "private/portos"),
        ("screen", "pairing_token_file", "private/screen-pairing.txt"),
        ("audit", "log_dir", "private/audit"),
        ("home", "dir", "home"),
    ] {
        if let Some(value) = table
            .get_mut(section)
            .and_then(toml::Value::as_table_mut)
            .and_then(|part| part.get_mut(key))
        {
            relocate(value, from, to, path, section == "codex");
        }
    }
    let codex = table.get_mut("codex").and_then(toml::Value::as_table_mut);
    if to == LEGACY {
        // The legacy layout has no exec role, so a handback turns the tools off.
        if let Some(codex) = codex {
            codex.remove("exec");
        }
    } else if let Some(exec) = codex
        .and_then(|codex| codex.get_mut("exec"))
        .and_then(toml::Value::as_table_mut)
    {
        for (key, path) in [
            ("token_file", "private/exec-token.txt"),
            ("workspace", "home/workspace"),
        ] {
            if let Some(value) = exec.get_mut(key) {
                relocate(value, from, to, path, false);
            }
        }
    }
    let encoded = toml::to_string(&table).map_err(|_| "encode install configuration")?;
    let config = echo_config::BridgeConfig::from_toml_str(&encoded).map_err(|_| "invalid install configuration")?;
    if config.echo.host != "127.0.0.1" {
        return Err("A2 configuration requires the local satellite");
    }
    Ok(encoded)
}

/// Move one installed path between the legacy and the native root. Codex's
/// assets lived beside the legacy binary, not under `bin/`.
fn relocate(value: &mut toml::Value, from: &str, to: &str, path: &str, codex: bool) {
    let matches = value
        .as_str()
        .and_then(|old| old.strip_prefix(from))
        .and_then(|old| old.strip_prefix('/'))
        .is_some_and(|old| old == path || (codex && path.strip_prefix("bin/") == Some(old)));
    if matches {
        let target = if to == LEGACY && codex {
            path.strip_prefix("bin/").unwrap_or(path)
        } else {
            path
        };
        *value = toml::Value::String(format!("{to}/{target}"));
    }
}
