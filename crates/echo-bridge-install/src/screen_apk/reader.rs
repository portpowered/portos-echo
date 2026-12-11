use std::io::{Read, Seek};

use echo_boot::Result;
use sha2::{Digest, Sha256};

use super::{DIGEST_LEN, format};

const STAGE: &str = "read selected screen APK";
const INTEGRITY: &str = "verify selected screen APK digest";

pub(crate) fn selected(mut slot: impl Read + Seek) -> Result<Option<Vec<u8>>> {
    if !seek_payload(&mut slot)? {
        return Ok(None);
    }
    let mut expected = [0; DIGEST_LEN];
    let mut size = [0; 4];
    slot.read_exact(&mut expected).map_err(|_| STAGE)?;
    slot.read_exact(&mut size).map_err(|_| STAGE)?;
    let size = u32::from_le_bytes(size);
    if size == 0 || size > format::APK_LIMIT {
        return Err(STAGE);
    }
    let mut apk = vec![0; size as usize];
    slot.read_exact(&mut apk).map_err(|_| STAGE)?;
    (Sha256::digest(&apk).as_slice() == expected)
        .then_some(Some(apk))
        .ok_or(INTEGRITY)
}

fn seek_payload(slot: &mut (impl Read + Seek)) -> Result<bool> {
    let tag = format::tag();
    let mut window = [0; 8192];
    let mut overlap = 0;
    loop {
        let read = slot.read(&mut window[overlap..]).map_err(|_| STAGE)?;
        if read == 0 {
            return Ok(false);
        }
        let end = overlap + read;
        if let Some(at) = window[..end].windows(tag.len()).position(|bytes| bytes == tag) {
            let trailing = i64::try_from(end - at - tag.len()).map_err(|_| STAGE)?;
            slot.seek_relative(-trailing).map_err(|_| STAGE)?;
            return Ok(true);
        }
        overlap = end.min(tag.len() - 1);
        window.copy_within(end - overlap..end, 0);
    }
}
