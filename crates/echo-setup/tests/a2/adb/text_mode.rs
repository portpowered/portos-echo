//! Model the redirected Windows C runtime stream at the fake adb boundary.

pub(super) fn translate(mut input: Vec<u8>) -> (Vec<u8>, Option<usize>) {
    let eof = input.iter().position(|byte| *byte == 0x1a);
    if let Some(offset) = eof {
        input.truncate(offset);
    }
    let mut bytes = input.into_iter().peekable();
    let mut delivered = Vec::new();
    while let Some(byte) = bytes.next() {
        if byte != b'\r' || bytes.peek() != Some(&b'\n') {
            delivered.push(byte);
        }
    }
    (delivered, eof)
}

#[cfg(test)]
#[test]
fn windows_text_mode_collapses_crlf_and_stops_at_first_ctrl_z() {
    let (bytes, offset) = translate(b"a\r\nb\rc\x1ad\r\n".to_vec());
    assert_eq!(offset, Some(6));
    assert_eq!(bytes, b"a\nb\rc");
    let (bytes, offset) = translate(b"a\n\\u001a\r".to_vec());
    assert_eq!(offset, None);
    assert_eq!(bytes, b"a\n\\u001a\r");
}
