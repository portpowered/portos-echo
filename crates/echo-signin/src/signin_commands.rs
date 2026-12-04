use crate::SigninError;
use echo_contracts::secret::Secret;
use reqwest::header::HeaderValue;
use std::io::Write;

pub(super) fn output(writer: &mut impl Write, text: &str) -> Result<(), SigninError> {
    writer
        .write_all(text.as_bytes())
        .and_then(|()| writer.flush())
        .map_err(|_| SigninError::Output)
}

/// The one API-key rule for the credential file and every writer of it:
/// drop one trailing LF or CRLF, then require a non-blank header value.
///
/// # Errors
/// `CredentialFile` for empty, control or non-header text; never the text.
pub fn api_key(mut text: String) -> Result<Secret<String>, SigninError> {
    if text.ends_with('\n') {
        text.pop();
        if text.ends_with('\r') {
            text.pop();
        }
    }
    if text.trim().is_empty() || text.chars().any(char::is_control) {
        return Err(SigninError::CredentialFile);
    }
    HeaderValue::from_str(&text).map_err(|_| SigninError::CredentialFile)?;
    Ok(Secret::new(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writer_failures_are_sanitized() {
        let mut writer = std::io::Cursor::new([0_u8; 3]);
        assert_eq!(output(&mut writer, "mode: api-key\n"), Err(SigninError::Output));
        assert_eq!(writer.into_inner(), *b"mod");
        assert_eq!(SigninError::Output.to_string(), "command output failed");
    }

    #[test]
    fn api_key_drops_one_line_ending_and_hides_diagnostics() {
        for value in ["synthetic-key", "synthetic-key\n", "synthetic-key\r\n"] {
            assert_eq!(api_key(value.into()).unwrap().expose(), "synthetic-key");
        }
        for value in ["", " ", "\n", "key\n\n", "key\r", "key\0", "key\t"] {
            assert_eq!(api_key(value.into()).err(), Some(SigninError::CredentialFile));
        }
        assert_eq!(SigninError::CredentialFile.to_string(), "invalid credential file");
    }
}
