pub(super) const APK_LIMIT: u32 = 32 * 1024 * 1024;
const TAG_SOURCE: &[u8; 26] = b"PORTOS_ECHO_APK_PAYLOAD_1!";

// Keep the on-disk tag out of the code that searches for it.
pub(super) fn tag() -> [u8; TAG_SOURCE.len()] {
    std::hint::black_box(*TAG_SOURCE).map(|byte| byte ^ 0xa5)
}
