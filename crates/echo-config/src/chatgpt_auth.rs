//! `[chatgpt_auth]` in a config file is no longer decoded (A5): it loads with a warning and is ignored.
//! Only its old field names remain, so secret-shaped keys under it are still refused.

pub(super) const FIELDS: &[&str] = &[
    "issuer",
    "client_id",
    "scopes",
    "usercode_endpoint",
    "device_token_endpoint",
    "token_endpoint",
    "authorization_endpoint",
    "verification_url",
    "device_redirect_uri",
    "browser_redirect_uri",
];
