//! Numeric loopback listen and dial addresses, checked before any socket opens.
use crate::Error;
use std::net::{Ipv4Addr, SocketAddr};

/// Parse a numeric `127.0.0.1:<port>` address. Port 0 is admitted only for an
/// `ephemeral` listener.
///
/// # Errors
/// Rejects hostnames/nonloopback inputs before any dial.
pub fn loopback(text: &str, ephemeral: bool) -> Result<SocketAddr, Error> {
    let address: SocketAddr = text.parse().map_err(|_| Error::Input)?;
    if address.ip() != Ipv4Addr::LOCALHOST || (!ephemeral && address.port() == 0) {
        return Err(Error::Input);
    }
    Ok(address)
}
