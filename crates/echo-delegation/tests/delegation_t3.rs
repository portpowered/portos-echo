//! T3 component proof: the Codex dynamic-tool dispatcher over a real MCP spoof on 127.0.0.1.
#![cfg(test)]
use echo_contracts::secret::Secret;
use echo_mcp_client::{TokenError, TokenProvider};

pub struct Token;
impl TokenProvider for Token {
    fn token(&self) -> impl Future<Output = Result<Secret<String>, TokenError>> + Send {
        std::future::ready(Ok(Secret::new("synthetic-token".into())))
    }
}

#[cfg(test)]
mod cases {
    mod codex;
}
