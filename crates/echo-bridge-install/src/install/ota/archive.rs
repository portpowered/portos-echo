use super::{Files, Release, Result};
use crate::install::files::ROOT;
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, Write},
    path::Path,
};
const MIB: u64 = 1024 * 1024;
const BRIDGE_LIMIT: u64 = 256 * MIB;
pub(super) const STAGE_SPACE: u64 = BRIDGE_LIMIT + 64 * MIB;

/// A root-private copy is immutable to the caller. Only after its exact
/// signed length and SHA-256 match may any compressed bytes be interpreted.
pub(super) fn receive(files: &Files<'_>, stage: &Path, mut input: impl Read, release: &Release) -> Result<()> {
    let mut archive = tempfile::tempfile_in(stage).map_err(|_| "no_space")?;
    copy_verified(&mut input, &mut archive, release.bytes, &release.sha256)?;
    archive.rewind().map_err(|_| "install")?;
    extract(files, stage, archive)
}

fn copy_verified(mut input: impl Read, mut output: impl Write, bytes: u64, digest: &str) -> Result<()> {
    let mut hash = Sha256::new();
    let mut remaining = bytes;
    let mut buffer = [0; 16_384];
    while remaining > 0 {
        let count = input
            .by_ref()
            .take(remaining)
            .read(&mut buffer)
            .map_err(|_| "download")?;
        if count == 0 {
            return Err("checksum");
        }
        remaining -= count as u64;
        hash.update(&buffer[..count]);
        output.write_all(&buffer[..count]).map_err(|_| "no_space")?;
    }
    let mut confirm = [0];
    input.read_exact(&mut confirm).map_err(|_| "checksum")?;
    if confirm != [1]
        || input.read(&mut confirm).map_err(|_| "download")? != 0
        || hex::encode(hash.finalize()) != digest
    {
        return Err("checksum");
    }
    Ok(())
}

// As with USB setup, only these four native files can enter a device stage.
// Archive paths, modes, links and ownership never select an output path.
const MEMBERS: [(&str, u64, u32); 4] = [
    ("bin/echo-bridge", BRIDGE_LIMIT, 0o755),
    ("bin/cacert.pem", MIB, 0o600),
    ("examples/bridge.echo.toml", MIB, 0o600),
    ("MANIFEST", MIB, 0o600),
];

fn extract(files: &Files<'_>, stage: &Path, archive: File) -> Result<()> {
    for dir in ["bin", "examples"] {
        files.directory(&stage.join(dir), ROOT, 0o700)?;
    }
    let mut tar = tar::Archive::new(GzDecoder::new(archive).take(512 * MIB));
    let mut seen = [false; 4];
    for entry in tar.entries().map_err(|_| "incompatible")?.raw(true) {
        let mut member = entry.map_err(|_| "incompatible")?;
        if !member.header().entry_type().is_file() {
            return Err("incompatible");
        }
        let Some(index) = MEMBERS
            .iter()
            .position(|(name, _, _)| member.path_bytes().as_ref() == name.as_bytes())
        else {
            continue;
        };
        let (name, limit, mode) = MEMBERS[index];
        let size = member.size();
        if seen[index] || size == 0 || size > limit {
            return Err("incompatible");
        }
        files.stage(&mut member, size, &stage.join(name), mode)?;
        seen[index] = true;
    }
    seen.into_iter().all(|v| v).then_some(()).ok_or("incompatible")
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::{fs, os::unix::fs::PermissionsExt};
    use tar::{Builder, EntryType, Header};

    fn fixture(extra: &str, kind: EntryType, count: usize) -> File {
        let mut archive = Builder::new(GzEncoder::new(tempfile::tempfile().unwrap(), Compression::fast()));
        let files = MEMBERS
            .iter()
            .take(count)
            .map(|(name, _, _)| (*name, EntryType::Regular));
        for (name, entry_type) in files.chain([(extra, kind)]) {
            let mut header = Header::new_ustar();
            header.set_size(4);
            header.set_mode(0o777);
            header.set_entry_type(entry_type);
            if entry_type == EntryType::Symlink {
                header.set_link_name("../bin/echo-bridge").unwrap();
            }
            archive.append_data(&mut header, name, b"test".as_slice()).unwrap();
        }
        let mut file = archive.into_inner().unwrap().finish().unwrap();
        file.rewind().unwrap();
        file
    }

    fn unpack(root: &Path, archive: File) -> Result<()> {
        let files = Files {
            root,
            root_uid: rustix::process::getuid().as_raw(),
            set_owner: |_, _| Ok(()),
        };
        extract(&files, root, archive)
    }

    #[test]
    fn a_complete_release_stages_only_the_four_fixed_paths_with_local_modes() {
        let root = tempfile::tempdir().unwrap();
        unpack(root.path(), fixture("extra", EntryType::Regular, 4)).unwrap();
        assert!(!root.path().join("extra").exists());
        for (name, _, mode) in MEMBERS {
            let path = root.path().join(name);
            assert_eq!(fs::read(&path).unwrap(), b"test");
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, mode);
        }
    }

    #[test]
    fn a_partial_release_duplicate_or_link_cannot_be_installed() {
        for (name, kind, count) in [
            ("other", EntryType::Regular, 3),
            ("MANIFEST", EntryType::Regular, 4),
            ("extra", EntryType::Symlink, 4),
        ] {
            let root = tempfile::tempdir().unwrap();
            assert_eq!(unpack(root.path(), fixture(name, kind, count)), Err("incompatible"));
        }
    }

    #[test]
    fn signed_length_hash_and_explicit_end_marker_all_must_match() {
        let digest = hex::encode(Sha256::digest(b"demo"));
        for bytes in [b"demo".as_slice(), b"demo\0", b"dem", b"Demo\x01", b"demo\x01x"] {
            assert_eq!(copy_verified(bytes, Vec::new(), 4, &digest), Err("checksum"));
        }
        let mut out = Vec::new();
        assert_eq!(copy_verified(b"demo\x01".as_slice(), &mut out, 4, &digest), Ok(()));
        assert_eq!(out, b"demo");
        let input = b"demo\x01".as_slice();
        assert_eq!(copy_verified(input, &mut [0; 2][..], 4, &digest), Err("no_space"));
    }
}
