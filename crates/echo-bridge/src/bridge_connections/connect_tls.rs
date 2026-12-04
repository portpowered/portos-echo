//! The phone-facing TLS pair. It is self-signed (CN `Echo`), made once and kept
//! in `<private>/connect-tls/` owner-only. The key never leaves the device and is
//! never printed: [`CertPair`]'s `Debug` names the certificate's length only.
use crate::Error;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use echo_contracts::secret::Secret;
use echo_core_api::{Clock as _, SystemClock};
use rcgen::{CertificateParams, DnType, KeyPair};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, pem::PemObject as _};
use std::{
    path::Path,
    time::{Duration, SystemTime},
};

/// The directory under the private directory that holds the pair.
pub(crate) const DIRECTORY: &str = "connect-tls";
const CERT_FILE: &str = "cert.pem";
const KEY_FILE: &str = "key.pem";
const DAY: Duration = Duration::from_hours(24);
const VALID_DAYS: u32 = 3650;

/// A DER certificate and its PKCS#8 key.
pub(crate) struct CertPair {
    pub(crate) cert_der: Vec<u8>,
    pub(crate) key_der: Secret<Vec<u8>>,
}

impl std::fmt::Debug for CertPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CertPair")
            .field("cert_der_len", &self.cert_der.len())
            .finish_non_exhaustive()
    }
}

/// Load the pair from `<private>/connect-tls/`, or make and store a new one when
/// either file is missing or unreadable. Files are written atomically, mode 0600.
pub(crate) fn load_or_create_cert(private: &Path) -> Result<CertPair, Error> {
    let directory = private.join(DIRECTORY);
    if let Some(pair) = load(&directory) {
        return Ok(pair);
    }
    let pair = generate(SystemClock.now().wall)?;
    let store = crate::bridge_state::store_io::write_atomic;
    // The key goes first, so a certificate on disk always has its key beside it.
    store(
        &directory.join(KEY_FILE),
        pem("PRIVATE KEY", pair.key_der.expose()).as_bytes(),
        0o600,
    )
    .map_err(|_| Error::Unavailable)?;
    store(
        &directory.join(CERT_FILE),
        pem("CERTIFICATE", &pair.cert_der).as_bytes(),
        0o600,
    )
    .map_err(|_| Error::Unavailable)?;
    Ok(pair)
}

fn load(directory: &Path) -> Option<CertPair> {
    let cert = std::fs::read(directory.join(CERT_FILE)).ok()?;
    let key = std::fs::read(directory.join(KEY_FILE)).ok()?;
    let cert = CertificateDer::from_pem_slice(&cert).ok()?;
    let key = PrivatePkcs8KeyDer::from_pem_slice(&key).ok()?;
    Some(CertPair {
        cert_der: cert.to_vec(),
        key_der: Secret::new(key.secret_pkcs8_der().to_vec()),
    })
}

fn generate(now: SystemTime) -> Result<CertPair, Error> {
    let since_epoch = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|_| Error::Unavailable)?;
    // rcgen takes `time` dates; build them from the epoch so no other date crate is needed.
    let epoch = rcgen::date_time_ymd(1970, 1, 1);
    let mut params = CertificateParams::default();
    params.distinguished_name.push(DnType::CommonName, "Echo");
    params.not_before = epoch + since_epoch.saturating_sub(DAY);
    params.not_after = epoch + since_epoch + DAY * VALID_DAYS;
    let key = KeyPair::generate().map_err(|_| Error::Unavailable)?;
    let cert = params.self_signed(&key).map_err(|_| Error::Unavailable)?;
    Ok(CertPair {
        cert_der: cert.der().to_vec(),
        key_der: Secret::new(key.serialize_der()),
    })
}

fn pem(label: &str, der: &[u8]) -> String {
    let body = STANDARD.encode(der);
    let mut text = format!("-----BEGIN {label}-----\n");
    for start in (0..body.len()).step_by(64) {
        text.push_str(body.get(start..body.len().min(start + 64)).unwrap_or_default());
        text.push('\n');
    }
    text.push_str("-----END ");
    text.push_str(label);
    text.push_str("-----\n");
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;
    use x509_parser::prelude::{FromDer as _, X509Certificate};

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    #[test]
    fn cert_is_created_once_with_private_modes() {
        let private = tempfile::tempdir().unwrap();
        let first = load_or_create_cert(private.path()).unwrap();
        let second = load_or_create_cert(private.path()).unwrap();
        assert_eq!(first.cert_der, second.cert_der);
        assert_eq!(first.key_der.expose(), second.key_der.expose());
        let directory = private.path().join(DIRECTORY);
        assert_eq!(mode(&directory), 0o700);
        assert_eq!(mode(&directory.join(CERT_FILE)), 0o600);
        assert_eq!(mode(&directory.join(KEY_FILE)), 0o600);
        let shown = format!("{first:?}");
        assert_eq!(
            shown,
            format!("CertPair {{ cert_der_len: {}, .. }}", first.cert_der.len())
        );
        let key_text = STANDARD.encode(first.key_der.expose());
        assert!(!shown.contains(&key_text[..16]));
    }

    #[test]
    fn cert_is_self_signed_echo_for_ten_years() {
        let pair = generate(SystemTime::UNIX_EPOCH + DAY * 20_000).unwrap();
        let (rest, cert) = X509Certificate::from_der(&pair.cert_der).unwrap();
        assert_eq!(rest, [0_u8; 0]);
        let names: Vec<_> = cert
            .subject()
            .iter_common_name()
            .map(|cn| cn.as_str().unwrap())
            .collect();
        assert_eq!(names, ["Echo"]);
        assert_eq!(cert.subject().to_string(), cert.issuer().to_string());
        let validity = cert.validity();
        let days = (validity.not_after.timestamp() - validity.not_before.timestamp()) / 86_400;
        assert_eq!(days, i64::from(VALID_DAYS) + 1);
        assert_eq!(validity.not_before.timestamp(), 19_999 * 86_400);
    }

    #[test]
    fn a_missing_key_replaces_the_pair() {
        let private = tempfile::tempdir().unwrap();
        let first = load_or_create_cert(private.path()).unwrap();
        std::fs::remove_file(private.path().join(DIRECTORY).join(KEY_FILE)).unwrap();
        let second = load_or_create_cert(private.path()).unwrap();
        assert_ne!(first.cert_der, second.cert_der);
        assert_eq!(load_or_create_cert(private.path()).unwrap().cert_der, second.cert_der);
    }
}
