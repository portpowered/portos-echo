use echo_boot::Result;
use sha2::{Digest, Sha256};

const V2: u32 = 0x7109_871a;
const V3: u32 = 0xf053_68c0;
const V31: u32 = 0x1b93_ad61;
const V32: u32 = 0x70e1_c89f;
const MAGIC: &[u8] = b"APK Sig Block 42";
const EOCD: &[u8] = b"PK\x05\x06";
const ZIP_END_LEN: usize = 22;

// The release build verifies signatures with apksigner. Here we compare the
// leaf certificate identities inside the digest-verified slot APKs. Android
// uses the leaf, and supported releases use one signer without key rotation.
pub(crate) fn screen_signer(apk: &[u8]) -> Result<[u8; 32]> {
    certificate(apk)
        .map(|der| Sha256::digest(der).into())
        .ok_or("cannot establish a single screen APK signer")
}

fn certificate(apk: &[u8]) -> Option<&[u8]> {
    let mut pairs = signing_pairs(apk)?;
    let (mut v2, mut v3) = (None, None);
    while !pairs.is_empty() {
        let (size, rest) = pairs.split_at_checked(8)?;
        let (pair, rest) = rest.split_at_checked(read_size(size)?)?;
        pairs = rest;
        let (id, value) = pair.split_at_checked(4)?;
        let cert = match u32::from_le_bytes(id.try_into().ok()?) {
            V2 if v2.is_none() => &mut v2,
            V3 if v3.is_none() => &mut v3,
            V2 | V3 | V31 | V32 => return None,
            _ => continue,
        };
        *cert = Some(leaf(value)?);
    }
    let cert = v2?;
    v3.is_none_or(|v3| v3 == cert).then_some(cert)
}

fn signing_pairs(apk: &[u8]) -> Option<&[u8]> {
    // A ZIP comment may follow the end record. Match its declared length as
    // well as the marker before using the central directory offset.
    let search_start = apk.len().saturating_sub(ZIP_END_LEN + usize::from(u16::MAX));
    let search_end = apk.len().checked_sub(ZIP_END_LEN)?;
    let end = (search_start..=search_end).rev().find(|&at| {
        let tail = &apk[at..];
        tail.starts_with(EOCD) && usize::from(u16::from_le_bytes([tail[20], tail[21]])) == tail.len() - ZIP_END_LEN
    })?;
    let zip_end = &apk[end..];
    let directory = usize::try_from(u32::from_le_bytes(zip_end[16..20].try_into().ok()?)).ok()?;
    let directory_len = usize::try_from(u32::from_le_bytes(zip_end[12..16].try_into().ok()?)).ok()?;
    if directory.checked_add(directory_len)? != end {
        return None;
    }
    let before_directory = apk.get(..directory)?.strip_suffix(MAGIC)?;
    let footer = before_directory.len().checked_sub(8)?;
    let size = read_size(&before_directory[footer..])?;
    let start = directory.checked_sub(size.checked_add(8)?)?;
    let (header, pairs) = before_directory.get(start..footer)?.split_at_checked(8)?;
    (read_size(header)? == size).then_some(pairs)
}

fn leaf(block: &[u8]) -> Option<&[u8]> {
    let (signers, trailing) = prefixed(block)?;
    let (signer, other_signers) = prefixed(signers)?;
    if !trailing.is_empty() || !other_signers.is_empty() {
        return None;
    }
    let (payload, _) = prefixed(signer)?;
    let (_, rest) = prefixed(payload)?; // Content digests.
    let (certificates, _) = prefixed(rest)?;
    let (leaf, _) = prefixed(certificates)?;
    (leaf.first() == Some(&0x30)).then_some(leaf)
}

fn prefixed(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let (size, bytes) = bytes.split_at_checked(4)?;
    let size = usize::try_from(u32::from_le_bytes(size.try_into().ok()?)).ok()?;
    bytes.split_at_checked(size)
}

fn read_size(bytes: &[u8]) -> Option<usize> {
    usize::try_from(u64::from_le_bytes(bytes.try_into().ok()?)).ok()
}
