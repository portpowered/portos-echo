//! Validate the logical URL at every hop. The HTTP client's own resolver only
//! returns public socket addresses, avoiding a second resolution after a check.
use reqwest::{
    Url,
    dns::{Addrs, Name, Resolve, Resolving},
};
use std::net::IpAddr;

/// Whether this is a syntactically valid public HTTPS media URI. DNS answers
/// are checked separately at connection time, including for every HLS child.
#[must_use]
pub fn valid_uri(input: &str) -> bool {
    parse(input).is_some()
}

fn safe_text(text: &str) -> bool {
    let bytes = text.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 8192
        && bytes.iter().enumerate().all(|(index, byte)| {
            byte.is_ascii_graphic()
                && !matches!(byte, b'\\' | b'#' | b'"' | b'<' | b'>')
                && (*byte != b'%'
                    || bytes
                        .get(index + 1..index + 3)
                        .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit)))
        })
}

pub(super) fn parse(input: &str) -> Option<Url> {
    if !safe_text(input) || !input.get(..8)?.eq_ignore_ascii_case("https://") {
        return None;
    }
    let authority = input[8..].split(['/', '?']).next()?;
    if authority.is_empty() || authority.contains(['@', '%']) || authority.ends_with(':') {
        return None;
    }
    let url = Url::parse(input).ok()?;
    let domain = url.domain()?;
    if domain.len() > 253
        || !domain.contains('.')
        || url.port() == Some(0)
        || domain.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
        || matches!(
            domain.rsplit('.').next()?,
            "localhost" | "local" | "internal" | "lan" | "home" | "arpa" | "test" | "invalid" | "example" | "onion"
        )
    {
        return None;
    }
    Some(url)
}

pub(super) fn join(base: &Url, child: &str) -> Option<Url> {
    if !safe_text(child) {
        return None;
    }
    if let Some(authority) = child.strip_prefix("//") {
        return parse(&format!("https://{authority}"));
    }
    if child.split(['/', '?']).next()?.contains(':') {
        return parse(child);
    }
    parse(base.join(child).ok()?.as_str())
}

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && a != 0
                && a < 224
                && !matches!(
                    (a, b, c),
                    (100, 64..=127, _) | (192, 0, 0) | (192, 88, 99) | (198, 18..=19, _)
                )
        }
        IpAddr::V6(ip) => {
            // Public unicast allocation only. Exclude special-purpose, tunnel
            // and documentation prefixes, including embedded IPv4 addresses.
            let [first, second, ..] = ip.segments();
            (0x2000..=0x3fff).contains(&first)
                && !matches!(
                    (first, second),
                    (0x2001, 0..=0x1ff | 0xdb8) | (0x2002, _) | (0x3fff, 0..=0xfff)
                )
        }
    }
}

pub(super) struct PublicDns;

impl Resolve for PublicDns {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let addrs = tokio::net::lookup_host((name.as_str(), 0))
                .await?
                .filter(|addr| public(addr.ip()))
                .take(16)
                .collect::<Vec<_>>();
            if addrs.is_empty() {
                return Err("media host unavailable".into());
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_clear_public_https_addresses_at_every_hop() {
        let base = parse("https://radio.example.com:8443/room/live?auth=a%20b").unwrap(); // lint-rules: allow-literal address validation only
        assert_eq!(join(&base, "../news").unwrap().path(), "/news");
        assert!(join(&base, "//example.com/audio").is_some());
        for value in [
            "http://example.com/",       // lint-rules: allow-literal address validation only
            "https://user@example.com/", // lint-rules: allow-literal address validation only
            "https://@example.com/",     // lint-rules: allow-literal address validation only
            "https://example.com/#x",    // lint-rules: allow-literal address validation only
            "https://example.com/a%2",   // lint-rules: allow-literal address validation only
            "https://example.com:0",     // lint-rules: allow-literal address validation only
            "https://example.com:/",     // lint-rules: allow-literal address validation only
            "https://host/",             // lint-rules: allow-literal address validation only
            "https://my.local",          // lint-rules: allow-literal address validation only
            "https://a.home.arpa",       // lint-rules: allow-literal address validation only
            "https://0x7f000001",        // lint-rules: allow-literal address validation only
            "https://127.1/",            // lint-rules: allow-literal address validation only
            "https://[::1]/",
            "https://127.0.0.1",
            "https://example.com/\\bad",  // lint-rules: allow-literal address validation only
            "https://example.com/path\n", // lint-rules: allow-literal address validation only
            "https://example.com/ñ",      // lint-rules: allow-literal address validation only
        ] {
            assert!(!valid_uri(value));
            assert!(join(&base, value).is_none());
        }
        for value in [
            "127.0.0.1",
            "0.0.0.0",
            "10.0.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "192.168.1.1",
            "198.18.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1", // lint-rules: allow-literal address validation only
            "::ffff:127.0.0.1",
            "fd00::1",     // lint-rules: allow-literal address validation only
            "2001:db8::1", // lint-rules: allow-literal address validation only
            "2002::1",     // lint-rules: allow-literal address validation only
        ] {
            assert!(!public(value.parse().unwrap()));
        }
        assert!(public("8.8.8.8".parse().unwrap()));
        assert!(public("2606:4700:4700::1111".parse().unwrap())); // lint-rules: allow-literal address validation only
    }
}
