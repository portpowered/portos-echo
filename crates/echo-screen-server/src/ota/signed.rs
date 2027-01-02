//! The pinned RSA public key is the release screen signer's public key.
//! Sign only this domain-separated, unambiguous sequence of ASCII fields.
use crate::screen_updates::stable;
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
use serde::{Deserialize, Serialize};

pub const METADATA_LIMIT: usize = 4096;
const MAX_DOWNLOAD: u64 = 256 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub version: String,
    pub bytes: u64,
    pub sha256: String,
    signature: String,
}

impl Release {
    /// Verify at both trust boundaries. No signing key or URL comes from the wire.
    ///
    /// # Errors
    /// Rejects an unprovisioned build, malformed manifest or invalid signature.
    pub fn verified(bytes: &[u8]) -> Result<Self, &'static str> {
        Self::check(bytes, option_env!("ECHO_OTA_PUBLIC_KEY").ok_or("unsupported")?)
    }

    fn check(input: &[u8], key: &str) -> Result<Self, &'static str> {
        if input.len() > METADATA_LIMIT {
            return Err("signature");
        }
        let value: Self = serde_json::from_slice(input).map_err(|_| "signature")?;
        if !stable(&value.version)
            || !(1..=MAX_DOWNLOAD).contains(&value.bytes)
            || value.sha256.len() != 64
            || !value
                .sha256
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return Err("signature");
        }
        let key = hex::decode(key).map_err(|_| "unsupported")?;
        let signature = hex::decode(&value.signature).map_err(|_| "signature")?;
        let message = format!(
            "portos-echo-ota-v1\narmv7\n{}\n{}\n{}\n",
            value.version, value.bytes, value.sha256
        );
        UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, key)
            .verify(message.as_bytes(), &signature)
            .map_err(|_| "signature")?;
        Ok(value)
    }

    /// Only a higher stable version or the final release of an installed prerelease.
    ///
    /// # Errors
    /// An unknown installed version requires a computer-assisted upgrade.
    pub fn newer_than(&self, installed: &str) -> Result<bool, &'static str> {
        let (base, prerelease) = installed.split_once('-').map_or((installed, false), |(s, _)| (s, true));
        if !stable(base) || !stable(&self.version) {
            return Err("incompatible");
        }
        let compare = numbers(&self.version).cmp(numbers(base));
        Ok(compare.is_gt() || (compare.is_eq() && prerelease))
    }
}

fn numbers(input: &str) -> impl Iterator<Item = u64> + '_ {
    input.split('.').filter_map(|v| v.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn version_order_is_numeric_and_never_offers_a_downgrade() {
        let release = Release {
            version: "1.10.0".into(),
            bytes: 1,
            sha256: "a".repeat(64),
            signature: String::new(),
        };
        for older in ["1.9.99", "0.90.1-clock.1", "1.10.0-dev.1"] {
            assert_eq!(release.newer_than(older), Ok(true));
        }
        for newer in ["1.10.0", "1.11.0-dev.1", "2.0.0"] {
            assert_eq!(release.newer_than(newer), Ok(false));
        }
        assert_eq!(release.newer_than("unknown"), Err("incompatible"));
    }

    #[test]
    fn release_ci_signature_covers_version_length_and_digest() {
        // SignEchoUpdate.java, a one-use test certificate and the four bytes "demo".
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/echo-update.json")).unwrap();
        let key = fixture["publicRsaDerHex"].as_str().unwrap();
        let signed = &fixture["release"];
        let good = Release::check(signed.to_string().as_bytes(), key).unwrap();
        assert_eq!(good.version, "1.10.0");
        assert_eq!(good.bytes, 4);
        for (field, change) in [
            ("version", json!("2.0.0")),
            ("bytes", json!(3)),
            ("sha256", json!("0".repeat(64))),
            ("signature", json!("00")),
        ] {
            let mut tampered = signed.clone();
            tampered[field] = change;
            assert_eq!(Release::check(tampered.to_string().as_bytes(), key), Err("signature"));
        }
        assert!(Release::check(signed.to_string().as_bytes(), "00").is_err());
    }

    #[test]
    fn metadata_does_not_supply_its_own_signer_or_destination() {
        let mut value = json!({"version":"1.2.3","bytes":5,"sha256":"a".repeat(64),"signature":"00"});
        assert_eq!(Release::check(value.to_string().as_bytes(), "00"), Err("signature"));
        value["url"] = json!("https://example.invalid"); // lint-rules: allow-literal rejected update metadata only
        assert!(serde_json::from_value::<Release>(value).is_err());
        assert!(Release::check(&[b' '; METADATA_LIMIT + 1], "00").is_err());
    }
}
