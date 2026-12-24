//! The boot firewall: the sole writer and the supervisor's read-only check.
mod table;
#[cfg(test)]
mod tests;

use std::{
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};

use crate::{HostOps, Log, Result, Role};
use table::{Rules, Table};

pub(crate) const WATCH: Duration = Duration::from_secs(5);
/// The phone-facing connection sign-in port (design 2026-12-02-mcp-connections.md).
/// IPv4 INPUT admits it from Wi-Fi; the bridge listens only while a sign-in waits.
pub const CONNECT_CALLBACK_PORT: u16 = 8765;
/// The multicast DNS group and port the bridge answers the fixed sign-in name
/// on. IPv4 INPUT admits it from Wi-Fi only while the bridge holds that port
/// (ADR 0039, 2026-12-24 amendment).
pub const SIGN_IN_NAME_GROUP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Family {
    V4,
    V6,
}

/// Runs the sole firewall writer until shutdown. Transient drift and command
/// failures are reported and retried on the next watch tick.
pub fn watch_firewall(host: &mut impl HostOps) {
    let mut last = None;
    while !host.shutdown() {
        let next = host.now() + WATCH;
        let health = inspect(host, true);
        if last != Some(health) {
            host.log(match health {
                Ok(()) => Log::FirewallReady,
                Err(stage) => Log::FirewallUnhealthy(stage),
            });
            last = Some(health);
        }
        while !host.shutdown() && host.now() < next {
            host.sleep(next.saturating_sub(host.now()));
        }
    }
}

/// Checks the live firewall and adb state without making any changes.
///
/// # Errors
/// Returns a stage error if any protection is absent or could not be verified.
pub(crate) fn check_firewall(host: &mut impl HostOps) -> Result<()> {
    // No rule depends on the resolvers. The Android host keeps this synchronous
    // read as its first Wi-Fi sample, so core starts at once when Wi-Fi is
    // already up; the Wi-Fi probe reports its own read failures.
    let _ = host.resolvers();
    inspect(host, false)
}

fn inspect(host: &mut impl HostOps, enforce: bool) -> Result<()> {
    let v4 = inspect_family(host, Family::V4, enforce);
    let v6 = inspect_family(host, Family::V6, enforce);
    let adb = host.usb_adb_only(enforce).and_then(|closed| {
        if closed {
            Ok(())
        } else {
            Err("USB-only adb unconfirmed")
        }
    });
    v4.and(v6).and(adb)
}

fn inspect_family(host: &mut impl HostOps, family: Family, enforce: bool) -> Result<()> {
    let Some(listing) = host.filter(family)? else {
        return match family {
            Family::V4 => Err("IPv4 filter tool missing"),
            Family::V6 if host.ipv6_disabled(enforce)? => Ok(()),
            Family::V6 => Err("IPv6 disable unconfirmed"),
        };
    };
    let wanted = Rules::new(family);
    let installed = Table::new(&listing);
    if !enforce {
        // The writer opens and closes the sign-in name on its own tick, so the
        // check says nothing about that rule.
        if wanted.matches(&installed) || wanted.matches_previous(&installed) || wanted.matches_legacy(&installed) {
            return Ok(());
        }
    } else {
        let name_waits = family == Family::V4 && sign_in_name_waits(host);
        if wanted.settled(&installed, name_waits) {
            return Ok(());
        }
        host.restore_filter(family, &wanted.transaction(&installed, name_waits))?;
        if host
            .filter(family)?
            .is_some_and(|text| wanted.settled(&Table::new(&text), name_waits))
        {
            return Ok(());
        }
    }
    Err(match family {
        Family::V4 => "IPv4 firewall unconfirmed",
        Family::V6 => "IPv6 firewall unconfirmed",
    })
}

/// Whether the bridge itself holds the multicast DNS port, which it does only
/// while a sign-in uses the fixed name. A socket list that cannot be read
/// counts as no: the port stays closed and nothing else is at risk.
fn sign_in_name_waits(host: &mut impl HostOps) -> bool {
    host.holds_udp(SIGN_IN_NAME_GROUP.port(), Role::Core.identity().uid)
        .unwrap_or(false)
}
