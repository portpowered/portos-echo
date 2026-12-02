//! Materialize the authenticated release in the host's private scratch tree.
use super::{OfflineBundle, allowed_file, hex_digest, new_member, read_manifest, safe_name};
use crate::{Failure, Result, release::Release};
use flate2::bufread::GzDecoder;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::{Path, PathBuf},
};

const TAR_LIMIT: u64 = 1024 * 1024 * 1024;
const MANIFEST_LIMIT: u64 = 64 * 1024; // The device reads the same manifest.
const INVALID: Failure = Failure("unsafe_release_archive");

pub(crate) fn snapshot_archive(release: &Release, root: PathBuf) -> Result<OfflineBundle> {
    let mut decoder = GzDecoder::new(release.bytes.as_slice()).take(TAR_LIMIT + 1);
    let (manifest, files) = unpack(&mut decoder, &root)?;
    check_padding(&mut decoder)?;
    if decoder.limit() == 0 || !decoder.into_inner().into_inner().is_empty() {
        return Err(INVALID);
    }
    let verified = read_manifest(&manifest)?;
    if verified.version != release.version || verified.files != files {
        return Err(Failure("manifest_mismatch"));
    }
    super::write_member(&root.join("MANIFEST"), &manifest)?;
    Ok(OfflineBundle {
        root,
        version: verified.version,
        native: verified.format == 2,
    })
}

fn unpack(reader: &mut impl Read, root: &Path) -> Result<(Vec<u8>, BTreeMap<String, String>)> {
    let mut archive = tar::Archive::new(reader);
    let mut files = BTreeMap::new();
    let mut manifest = None;
    for entry in archive.entries().map_err(|_| INVALID)?.raw(true) {
        let mut entry = entry.map_err(|_| INVALID)?;
        let path = entry.path_bytes();
        let name = std::str::from_utf8(&path).map_err(|_| INVALID)?.to_owned();
        if !entry.header().entry_type().is_file() || !safe_name(&name) || !allowed_file(&name) {
            return Err(INVALID);
        }
        if name == "MANIFEST" {
            if manifest.is_some() || entry.size() > MANIFEST_LIMIT {
                return Err(INVALID);
            }
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).map_err(|_| INVALID)?;
            if bytes.len() as u64 != entry.size() {
                return Err(INVALID);
            }
            manifest = Some(bytes);
        } else {
            if files.contains_key(&name) {
                return Err(INVALID);
            }
            let size = entry.size();
            files.insert(name.clone(), write_and_hash(&mut entry, &root.join(&name), size)?);
        }
    }
    Ok((manifest.ok_or(INVALID)?, files))
}

fn write_and_hash(reader: &mut impl Read, path: &Path, mut size: u64) -> Result<String> {
    let mut file = new_member(path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 16 * 1024];
    loop {
        let count = reader.read(&mut buffer).map_err(|_| INVALID)?;
        if count == 0 {
            break;
        }
        size = size.checked_sub(count as u64).ok_or(INVALID)?;
        hash.update(&buffer[..count]);
        file.write_all(&buffer[..count])
            .map_err(|_| Failure("temporary_files_failed"))?;
    }
    if size != 0 {
        return Err(INVALID);
    }
    Ok(hex_digest(&hash.finalize()))
}

fn check_padding(reader: &mut impl Read) -> Result<()> {
    let mut buffer = [0; 16 * 1024];
    loop {
        let count = reader.read(&mut buffer).map_err(|_| INVALID)?;
        if count == 0 {
            return Ok(());
        }
        if buffer[..count].iter().any(|&byte| byte != 0) {
            return Err(INVALID);
        }
    }
}
