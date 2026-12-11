mod format;

use std::io::{self, Write};

const EMBEDDED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/screen-apk.bin"));
const DIGEST_LEN: usize = 32;

/// Prints the bridge's `version` and the embedded screen APK's digest.
///
/// # Errors
///
/// When `out` cannot be written.
pub fn version(mut out: impl Write, version: &str) -> io::Result<()> {
    writeln!(out, "echo-bridge {version}")?;
    write!(out, "screen APK SHA-256: ")?;
    let record = std::hint::black_box(EMBEDDED);
    let tag = format::tag();
    if let Some(digest) = record
        .strip_prefix(tag.as_slice())
        .and_then(|bytes| bytes.get(..DIGEST_LEN))
    {
        for byte in digest {
            write!(out, "{byte:02x}")?;
        }
        writeln!(out)
    } else {
        writeln!(out, "unavailable")
    }
}

#[cfg(any(target_os = "android", target_os = "linux"))]
mod reader;
#[cfg(any(target_os = "android", target_os = "linux"))]
pub(super) use reader::selected;

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
mod signer;
#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
pub(super) use signer::screen_signer;
#[cfg(target_os = "android")]
pub(super) const APK_LIMIT: u32 = format::APK_LIMIT;

#[cfg(all(test, target_os = "linux"))]
pub(super) fn fixture_record(apk: &[u8]) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let size = u32::try_from(apk.len())
        .unwrap_or_else(|_| unreachable!("fixture APK too large"))
        .to_le_bytes();
    [
        format::tag().as_slice(),
        Sha256::digest(apk).as_slice(),
        size.as_slice(),
        apk,
    ]
    .concat()
}

#[cfg(all(test, target_os = "linux"))]
pub(super) fn embedded_fixture() -> Option<Vec<u8>> {
    selected(std::io::Cursor::new(EMBEDDED)).unwrap_or_else(|stage| unreachable!("{stage}"))
}
