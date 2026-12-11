//! The doctor's egress probe: one TCP connect as the core identity, in-process.
//! Athena ships no `/system/bin/nc`, and toybox `nc` has no `-z`, so no tool is executed.
use std::{
    net::{TcpStream, ToSocketAddrs},
    time::Duration,
};

use echo_core_api::{Clock, SystemClock};

/// True when any resolved address of `host:port` accepts a TCP connection within `budget` in total.
pub(in crate::install) fn reachable(host: &str, port: u16, budget: Duration) -> bool {
    let deadline = SystemClock.now().monotonic + budget;
    let Ok(addresses) = (host, port).to_socket_addrs() else {
        return false;
    };
    for address in addresses {
        let remaining = deadline.saturating_sub(SystemClock.now().monotonic);
        if remaining.is_zero() {
            return false;
        }
        if TcpStream::connect_timeout(&address, remaining).is_ok() {
            return true;
        }
    }
    false
}
