//! Google Maps for the screen's `Map` and the runner's `maps_route` (design
//! 2026-12-02-a2ui-screen.md, sections 4.2 and 4.4). The key is a secret: it
//! never enters a diagnostic, a `Debug` rendering or a trace.
use crate::{ConfigError, config_decode::Fields, config_validate::http_url};

/// The Routes API origin `maps_route` calls when `maps.routes_url` is unset.
pub const ROUTES_URL: &str = "https://routes.googleapis.com";
/// Every key the `[maps]` table accepts.
pub(super) const KEYS: &[&str] = &["google_api_key", "home", "routes_url"];
const KEY_MAX: usize = 128;
const HOME_MAX: usize = 200;

/// A Google Maps Platform API key. Its `Debug` rendering is redacted.
#[derive(Clone, PartialEq, Eq)]
pub struct MapsKey(String);

impl MapsKey {
    /// The key itself, for the `X-Goog-Api-Key` header and the paired page.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for MapsKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("MapsKey(redacted)")
    }
}

/// `[maps]`: without a key the screen offers no `Map` and the runner no `maps_route`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapsConfig {
    pub google_api_key: Option<MapsKey>,
    /// Where routes start when the user names no origin: `"lat,lng"` or an address.
    pub home: Option<String>,
    /// The Routes API origin; a loopback `http:` origin is for tests.
    pub routes_url: String,
}

impl Default for MapsConfig {
    fn default() -> Self {
        Self {
            google_api_key: None,
            home: None,
            routes_url: ROUTES_URL.into(),
        }
    }
}

impl MapsConfig {
    /// Maps are offered: a key is configured.
    #[must_use]
    pub fn offered(&self) -> bool {
        self.google_api_key.is_some()
    }
}

pub(super) fn decode(value: Option<toml::de::DeValue<'_>>) -> Result<MapsConfig, ConfigError> {
    let Some(value) = value else {
        return Ok(MapsConfig::default());
    };
    let mut fields = Fields::new(value, "maps")?;
    let key: Option<String> = fields.optional("google_api_key")?;
    let home: Option<String> = fields.optional("home")?;
    let routes_url: Option<String> = fields.optional("routes_url")?;
    fields.finish()?;
    let key = key.filter(|key| !key.is_empty());
    if key.as_deref().is_some_and(|key| {
        key.len() > KEY_MAX
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    }) {
        return Err(ConfigError::new(
            "maps.google_api_key",
            "expected letters, digits, '-' and '_' only",
        ));
    }
    if home
        .as_deref()
        .is_some_and(|home| home.trim().is_empty() || home.len() > HOME_MAX || home.chars().any(char::is_control))
    {
        return Err(ConfigError::new(
            "maps.home",
            "expected a nonblank place of at most 200 bytes without controls",
        ));
    }
    let routes_url = routes_url.unwrap_or_else(|| ROUTES_URL.into());
    if !routes_origin(&routes_url) {
        return Err(ConfigError::new(
            "maps.routes_url",
            "expected an HTTPS origin, or a loopback HTTP origin for tests",
        ));
    }
    Ok(MapsConfig {
        google_api_key: key.map(MapsKey),
        home,
        routes_url: routes_url.trim_end_matches('/').into(),
    })
}

/// An origin with no path, query, fragment or credentials: `https:` anywhere,
/// `http:` only on a loopback address.
fn routes_origin(url: &str) -> bool {
    if !http_url(url) {
        return false;
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    let authority = rest.strip_suffix('/').unwrap_or(rest);
    if authority.is_empty() || authority.contains(['/', '?', '#']) {
        return false;
    }
    if scheme == "https" {
        return true;
    }
    let host = if authority.starts_with('[') {
        authority
            .split_once(']')
            .map_or("", |(host, _)| host)
            .trim_start_matches('[')
    } else {
        authority.split(':').next().unwrap_or_default()
    };
    scheme == "http"
        && host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

#[cfg(test)]
mod tests {
    use crate::BridgeConfig;

    const MINIMAL: &str = "[echo]\nhost='echo.example.invalid'\n[live]\ncredential_file='absent/live'\n[agent]\n[mcp]\n[screen]\npairing_token_file='absent/pairing'\n[audit]\nlog_dir='absent/logs'\n";

    fn parse(table: &str) -> Result<super::MapsConfig, crate::ConfigError> {
        BridgeConfig::from_toml_str(&format!("{MINIMAL}\n{table}")).map(|config| config.maps)
    }

    #[test]
    fn maps_default_to_not_offered_and_read_the_documented_keys() {
        let omitted = parse("").unwrap();
        assert!(!omitted.offered());
        assert_eq!(omitted.routes_url, super::ROUTES_URL);
        let empty = parse("[maps]\ngoogle_api_key = ''").unwrap();
        assert!(!empty.offered(), "an empty key offers nothing");
        let configured =
            parse("[maps]\ngoogle_api_key = 'fake-maps-key'\nhome = '52.52,13.40'\nroutes_url = 'http://127.0.0.1:9/'")
                .unwrap();
        assert!(configured.offered());
        assert_eq!(configured.google_api_key.as_ref().unwrap().expose(), "fake-maps-key");
        assert_eq!(configured.home.as_deref(), Some("52.52,13.40"));
        assert_eq!(configured.routes_url, "http://127.0.0.1:9");
        let rendered = format!("{configured:?}");
        assert!(!rendered.contains("fake-maps-key"), "{rendered}");
    }

    #[test]
    fn maps_errors_name_the_field_and_never_the_value() {
        for (table, expected) in [
            (
                "[maps]\ngoogle_api_key = 'SYNTHETIC VALUE'",
                "maps.google_api_key: expected letters, digits, '-' and '_' only",
            ),
            (
                "[maps]\ngoogle_api_key = 7",
                "maps.google_api_key: invalid type or value",
            ),
            (
                "[maps]\nhome = '  '",
                "maps.home: expected a nonblank place of at most 200 bytes without controls",
            ),
            (
                "[maps]\nroutes_url = 'http://SYNTHETIC_VALUE.example'", // lint-rules: allow-literal never fetched
                "maps.routes_url: expected an HTTPS origin, or a loopback HTTP origin for tests",
            ),
            (
                "[maps]\nroutes_url = 'https://r.example/SYNTHETIC_VALUE'", // lint-rules: allow-literal never fetched
                "maps.routes_url: expected an HTTPS origin, or a loopback HTTP origin for tests",
            ),
            ("[maps]\nSYNTHETIC_VALUE = 1", "maps: unknown field"),
        ] {
            let error = parse(table).unwrap_err();
            assert_eq!(error.to_string(), expected, "{table}");
            assert!(!format!("{error:?}").contains("SYNTHETIC"), "{table}");
        }
    }
}
