//! Port OS device linking for the bridge, from the shared `portos-rs` crates:
//! the OAuth client, its grant store and the loopback fixture (`portos-auth`)
//! and the endpoint pairing exchange (`portos-device`). The bridge and the lab
//! keep importing them from here.

/// Loopback-only authorization fixture; never enabled by the production bridge.
#[cfg(feature = "mock")]
pub use portos_auth::mock;
pub use portos_auth::{
    AuthClient, AuthError, AuthOptions, CredentialStore, DESKTOP_CLIENT_ID, EndpointGrant, EndpointTokenSource,
    FileStore, GrantBackup, GrantRecord, GrantStatus, LinkClient, LinkFailure, LinkInstructions, TokenFuture,
    TokenProvider,
};
pub use portos_device::{
    EndpointExchange, EndpointInstall, EndpointInstallExchange, EndpointRegistration, ExchangeError, RouteScan,
    Unanswered, new_request_id,
};
