use std::{fmt::Write as _, net::IpAddr, time::Duration};

use crate::{HostOps, Log, Result};

pub(crate) const WATCH: Duration = Duration::from_secs(5);
/// Egress is open (ADR 0039, 2026-12-03 amendment). The one OUTPUT drop keeps
/// non-root local processes, such as the screen's `WebView`, off root adbd.
const ADB_LOCAL: &str = "-A OUTPUT -o lo -p tcp -m tcp --dport 5555 -m owner ! --uid-owner 0 -j DROP";
const ADB_GUARD: &str = "-A INPUT ! -i lo -p tcp -m tcp --dport 5555 -j DROP";
const INPUT_POLICY: &str = "-P INPUT DROP";
/// The egress lock that boot firewalls before 2026-12-03 installed. The writer
/// flushes, unhooks and deletes it. The check still accepts it, hooked first in
/// OUTPUT and opening with the same root-only adb drop, because an update or a
/// rollback can pair this checker with the earlier release's writer.
const LEGACY_CHAIN: &str = "echo_out";
const LEGACY_HOOK: &str = "-A OUTPUT -j echo_out";
const LEGACY_ADB: &str = "-A echo_out -p tcp -m tcp --dport 5555 -m owner ! --uid-owner 0 -j DROP";
const TRANSPORT: &[&str] = &[
    "-A OUTPUT -o wlan0 -j ACCEPT",
    "-A OUTPUT -o lo -j ACCEPT",
    "-A INPUT -i lo -j ACCEPT",
    "-A INPUT -i wlan0 -p tcp -m state --state RELATED,ESTABLISHED -j ACCEPT",
    "-A INPUT -i wlan0 -p udp -m state --state RELATED,ESTABLISHED -j ACCEPT",
];
const V4_TRANSPORT: &[&str] = &[
    "-A INPUT -i wlan0 -p udp -m udp --sport 67 --dport 68 -j ACCEPT",
    "-A INPUT -p icmp -m state --state RELATED,ESTABLISHED -j ACCEPT",
];
const V6_TRANSPORT: &[&str] = &[
    "-A INPUT -p ipv6-icmp -j ACCEPT",
    "-A INPUT -i wlan0 -p udp -m udp --sport 547 --dport 546 -j ACCEPT",
];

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
    if wanted.matches(&installed) || (!enforce && wanted.matches_legacy(&installed)) {
        return Ok(());
    }
    if enforce {
        host.restore_filter(family, &wanted.transaction(&installed))?;
        if host
            .filter(family)?
            .is_some_and(|text| wanted.matches(&Table::new(&text)))
        {
            return Ok(());
        }
    }
    Err(match family {
        Family::V4 => "IPv4 firewall unconfirmed",
        Family::V6 => "IPv6 firewall unconfirmed",
    })
}

struct Rules {
    transport: Vec<&'static str>,
}

impl Rules {
    fn new(family: Family) -> Self {
        let transport = match family {
            Family::V4 => V4_TRANSPORT,
            Family::V6 => V6_TRANSPORT,
        };
        Self {
            transport: [TRANSPORT, transport].concat(),
        }
    }

    fn matches(&self, table: &Table) -> bool {
        self.inbound(table) && !table.mentions(LEGACY_CHAIN) && table.hook_at_head("OUTPUT", ADB_LOCAL)
    }

    /// The earlier release's table: every inbound guard, and the root-only adb
    /// drop as the first rule every OUTPUT packet meets.
    fn matches_legacy(&self, table: &Table) -> bool {
        self.inbound(table)
            && table.contains("-N echo_out")
            && table.hook_at_head("OUTPUT", LEGACY_HOOK)
            && table.rules(LEGACY_CHAIN).next() == Some(LEGACY_ADB)
    }

    fn inbound(&self, table: &Table) -> bool {
        table.contains(INPUT_POLICY)
            && table.hook_at_head("INPUT", ADB_GUARD)
            && self.transport.iter().all(|rule| table.contains(rule))
    }

    fn transaction(&self, table: &Table) -> String {
        // The fork's MIT-licensed lockdown.sh uses one --noflush filter
        // transaction. --noflush leaves every chain the transaction does not
        // name, so the legacy chain is flushed, unhooked and deleted by name.
        let mut out = String::from("*filter\n-P INPUT DROP\n");
        if table.mentions(LEGACY_CHAIN) {
            let _ = writeln!(out, "-F {LEGACY_CHAIN}");
            for _ in 0..table.count(LEGACY_HOOK) {
                let _ = writeln!(out, "-D OUTPUT -j {LEGACY_CHAIN}");
            }
            let _ = writeln!(out, "-X {LEGACY_CHAIN}");
        }
        for (chain, rule) in [("OUTPUT", ADB_LOCAL), ("INPUT", ADB_GUARD)] {
            let spec = &rule[3 + chain.len() + 1..];
            for _ in 0..table.count(rule) {
                let _ = writeln!(out, "-D {chain} {spec}");
            }
            let _ = writeln!(out, "-I {chain} 1 {spec}");
        }
        for &rule in &self.transport {
            if !table.contains(rule) {
                let _ = writeln!(out, "{rule}");
            }
        }
        out.push_str("COMMIT\n");
        out
    }
}

struct Table(Vec<String>);

impl Table {
    fn new(listing: &str) -> Self {
        Self(listing.lines().map(normalize).collect())
    }

    fn contains(&self, rule: &str) -> bool {
        self.0.iter().any(|line| line == rule)
    }

    fn mentions(&self, chain: &str) -> bool {
        self.0.iter().any(|line| line.split(' ').any(|token| token == chain))
    }

    fn count(&self, rule: &str) -> usize {
        self.0.iter().filter(|line| *line == rule).count()
    }

    fn rules<'a>(&'a self, chain: &'a str) -> impl Iterator<Item = &'a str> {
        self.0.iter().map(String::as_str).filter(move |line| {
            line.strip_prefix("-A ")
                .and_then(|s| s.split_once(' '))
                .is_some_and(|(name, _)| name == chain)
        })
    }

    fn hook_at_head(&self, chain: &str, rule: &str) -> bool {
        self.rules(chain).next() == Some(rule) && self.count(rule) == 1
    }
}

fn normalize(line: &str) -> String {
    let mut tokens = line.split_whitespace();
    let mut rule = Vec::new();
    while let Some(token) = tokens.next() {
        let token = if matches!(token, "icmpv6" | "icmp6") {
            "ipv6-icmp"
        } else {
            token
        };
        rule.push(token.to_owned());
        if token == "-d"
            && let Some(destination) = tokens.next()
        {
            rule.push(normalize_destination(destination));
        }
    }
    rule.join(" ")
}

fn normalize_destination(destination: &str) -> String {
    let (addr, prefix) = match destination.split_once('/') {
        Some((addr, prefix)) => match prefix.parse::<u8>() {
            Ok(prefix) => (addr, Some(prefix)),
            Err(_) => return destination.to_owned(),
        },
        None => (destination, None),
    };
    let Ok(addr) = addr.parse::<IpAddr>() else {
        return destination.to_owned();
    };
    let full = if addr.is_ipv4() { 32 } else { 128 };
    format!("{addr}/{}", prefix.unwrap_or(full))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firewall_normalizes_kernel_host_addresses_and_ipv6_spelling() {
        assert_eq!(
            normalize("  -A stock_net -d 2001:0DB8::0053 -p udp  -m udp --dport 53 -j RETURN"), // lint-rules: allow-literal inert filter input, parsed only
            "-A stock_net -d 2001:db8::53/128 -p udp -m udp --dport 53 -j RETURN" // lint-rules: allow-literal inert filter output, compared only
        );
        assert_eq!(
            normalize("-A stock_net -d 192.0.2.53 -j RETURN"),
            "-A stock_net -d 192.0.2.53/32 -j RETURN"
        );
        assert_eq!(normalize("-A OUTPUT -o lo -j ACCEPT"), "-A OUTPUT -o lo -j ACCEPT");
    }

    #[test]
    fn firewall_removes_a_legacy_egress_chain_before_hooking_the_adb_guards() {
        let legacy = Table::new(concat!(
            "-P INPUT DROP\n",
            "-P OUTPUT DROP\n",
            "-N echo_out\n",
            "-A OUTPUT -j echo_out\n",
            "-A OUTPUT -j echo_out\n",
            "-A INPUT ! -i lo -p tcp -m tcp --dport 5555 -j DROP\n",
            "-A echo_out -o lo -j RETURN\n",
            "-A echo_out -m owner --gid-owner 3990 -j RETURN\n",
            "-A echo_out -j DROP\n",
        ));
        let rules = Rules::new(Family::V4);
        assert!(!rules.matches(&legacy));
        let transaction = rules.transaction(&legacy);
        let lines: Vec<_> = transaction.lines().take(8).collect();
        assert_eq!(
            lines,
            [
                "*filter",
                "-P INPUT DROP",
                "-F echo_out",
                "-D OUTPUT -j echo_out",
                "-D OUTPUT -j echo_out",
                "-X echo_out",
                "-I OUTPUT 1 -o lo -p tcp -m tcp --dport 5555 -m owner ! --uid-owner 0 -j DROP",
                "-D INPUT ! -i lo -p tcp -m tcp --dport 5555 -j DROP",
            ]
        );
        assert_eq!(transaction.matches("echo_out").count(), 4);
    }

    #[test]
    fn firewall_without_a_legacy_chain_names_none_and_drops_nothing_outbound() {
        let rules = Rules::new(Family::V6);
        let transaction = rules.transaction(&Table::new("-P INPUT ACCEPT\n-P OUTPUT DROP\n"));
        assert!(!transaction.contains("echo_out"));
        let drops: Vec<_> = transaction
            .lines()
            .filter(|line| line.contains("OUTPUT") && line.ends_with("-j DROP"))
            .collect();
        assert_eq!(
            drops,
            ["-I OUTPUT 1 -o lo -p tcp -m tcp --dport 5555 -m owner ! --uid-owner 0 -j DROP"]
        );
        let installed: String = [INPUT_POLICY, ADB_LOCAL, ADB_GUARD]
            .iter()
            .chain(&rules.transport)
            .flat_map(|rule| [*rule, "\n"])
            .collect();
        assert!(rules.matches(&Table::new(&installed)));
        assert!(!rules.matches(&Table::new(&format!("{installed}-N echo_out\n"))));
    }

    #[test]
    fn firewall_check_accepts_the_earlier_release_table_only_with_its_adb_drop_first() {
        let rules = Rules::new(Family::V4);
        let listing = |chain: &[&str]| -> String {
            [INPUT_POLICY, "-N echo_out", LEGACY_HOOK, ADB_GUARD]
                .iter()
                .chain(chain)
                .chain(&rules.transport)
                .flat_map(|rule| [*rule, "\n"])
                .collect()
        };
        let legacy = Table::new(&listing(&[LEGACY_ADB, "-A echo_out -j DROP"]));
        assert!(rules.matches_legacy(&legacy));
        assert!(!rules.matches(&legacy));
        let unguarded = Table::new(&listing(&["-A echo_out -j DROP", LEGACY_ADB]));
        assert!(!rules.matches_legacy(&unguarded));
        let open_input = Table::new(&listing(&[LEGACY_ADB]).replace(INPUT_POLICY, "-P INPUT ACCEPT"));
        assert!(!rules.matches_legacy(&open_input));
    }
}
