//! The filter table the boot firewall wants, and how it differs from the live one.
use std::{fmt::Write as _, net::IpAddr};

use super::{CONNECT_CALLBACK_PORT, Family, SIGN_IN_NAME_GROUP};

/// Egress is open (ADR 0039, 2026-12-03 amendment). The loopback OUTPUT drops
/// keep non-root local processes, such as the screen's `WebView` and the exec
/// role, off root adbd: TCP 5555 and adbd's loopback listener on 5037. They
/// head OUTPUT in this order; the release before 5037 checks only 5555 first.
const ADB_LOCAL_PORTS: [u16; 2] = [5555, 5037];
pub(super) const ADB_GUARD: &str = "-A INPUT ! -i lo -p tcp -m tcp --dport 5555 -j DROP";
pub(super) const INPUT_POLICY: &str = "-P INPUT DROP";
/// The egress lock that boot firewalls before 2026-12-03 installed. The writer
/// flushes, unhooks and deletes it. The check still accepts it, hooked first in
/// OUTPUT and opening with the same root-only adb drop, because an update or a
/// rollback can pair this checker with the earlier release's writer.
const LEGACY_CHAIN: &str = "echo_out";
pub(super) const LEGACY_HOOK: &str = "-A OUTPUT -j echo_out";
pub(super) const LEGACY_ADB: &str = "-A echo_out -p tcp -m tcp --dport 5555 -m owner ! --uid-owner 0 -j DROP";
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

pub(super) struct Rules {
    pub(super) adb_local: [String; 2],
    pub(super) transport: Vec<&'static str>,
    /// IPv4's callback port, once after the transport rules. Only `matches` and
    /// the writer insist on it, so the check admits an earlier table.
    pub(super) admit: Option<String>,
    /// IPv4's multicast DNS port, present exactly while a sign-in uses the
    /// fixed name. No check insists on it either way; only the writer does.
    pub(super) name: Option<String>,
}

pub(super) fn connect_callback() -> String {
    format!("-A INPUT -i wlan0 -p tcp -m tcp --dport {CONNECT_CALLBACK_PORT} -j ACCEPT")
}

/// Narrowed to the group, as the responder is bound to the group's address.
pub(super) fn sign_in_name() -> String {
    let (group, port) = (SIGN_IN_NAME_GROUP.ip(), SIGN_IN_NAME_GROUP.port());
    format!("-A INPUT -d {group}/32 -i wlan0 -p udp -m udp --dport {port} -j ACCEPT")
}

fn adb_local(port: u16) -> String {
    format!("-A OUTPUT -o lo -p tcp -m tcp --dport {port} -m owner ! --uid-owner 0 -j DROP")
}

impl Rules {
    pub(super) fn new(family: Family) -> Self {
        let (transport, admit, name) = match family {
            Family::V4 => (V4_TRANSPORT, Some(connect_callback()), Some(sign_in_name())),
            Family::V6 => (V6_TRANSPORT, None, None),
        };
        Self {
            adb_local: ADB_LOCAL_PORTS.map(adb_local),
            transport: [TRANSPORT, transport].concat(),
            admit,
            name,
        }
    }

    pub(super) fn matches(&self, table: &Table) -> bool {
        self.inbound(table)
            && self.admit.iter().all(|rule| table.count(rule) == 1)
            && !table.mentions(LEGACY_CHAIN)
            && table.hooks_at_head("OUTPUT", &self.adb_local)
    }

    /// What the writer leaves behind: the wanted table, and the sign-in name's
    /// port open exactly once or not at all.
    pub(super) fn settled(&self, table: &Table, name_waits: bool) -> bool {
        let wanted = usize::from(name_waits);
        self.matches(table) && self.name.iter().all(|rule| table.count(rule) == wanted)
    }

    /// The tables of the releases before the 5037 drop or the callback port:
    /// open, with the 5555 drop first in OUTPUT. Only the check accepts them,
    /// so a rollback that pairs this check with such a writer keeps the roles up.
    pub(super) fn matches_previous(&self, table: &Table) -> bool {
        let [first, _] = &self.adb_local;
        self.inbound(table) && !table.mentions(LEGACY_CHAIN) && table.hook_at_head("OUTPUT", first)
    }

    /// The earlier release's table: every inbound guard, and the root-only adb
    /// drop as the first rule every OUTPUT packet meets.
    pub(super) fn matches_legacy(&self, table: &Table) -> bool {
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

    pub(super) fn transaction(&self, table: &Table, name_waits: bool) -> String {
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
        // Each guard goes in at position 1, so the loopback drops go in reverse
        // and end at the head of OUTPUT in ADB_LOCAL_PORTS order.
        let heads = self.adb_local.iter().rev().map(|rule| ("OUTPUT", rule.as_str()));
        for (chain, rule) in heads.chain([("INPUT", ADB_GUARD)]) {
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
        let admit = self.admit.iter().map(|rule| (rule, 1));
        let name = self.name.iter().map(|rule| (rule, usize::from(name_waits)));
        for (rule, wanted) in admit.chain(name).filter(|(rule, wanted)| table.count(rule) != *wanted) {
            for _ in 0..table.count(rule) {
                let _ = writeln!(out, "-D {}", &rule[3..]);
            }
            for _ in 0..wanted {
                let _ = writeln!(out, "{rule}");
            }
        }
        out.push_str("COMMIT\n");
        out
    }
}

pub(super) struct Table(Vec<String>);

impl Table {
    pub(super) fn new(listing: &str) -> Self {
        Self(listing.lines().map(normalize).collect())
    }

    fn contains(&self, rule: &str) -> bool {
        self.0.iter().any(|line| line == rule)
    }

    fn mentions(&self, chain: &str) -> bool {
        self.0.iter().any(|line| line.split(' ').any(|token| token == chain))
    }

    pub(super) fn count(&self, rule: &str) -> usize {
        self.0.iter().filter(|line| *line == rule).count()
    }

    pub(super) fn rules<'a>(&'a self, chain: &'a str) -> impl Iterator<Item = &'a str> {
        self.0.iter().map(String::as_str).filter(move |line| {
            line.strip_prefix("-A ")
                .and_then(|s| s.split_once(' '))
                .is_some_and(|(name, _)| name == chain)
        })
    }

    fn hook_at_head(&self, chain: &str, rule: &str) -> bool {
        self.rules(chain).next() == Some(rule) && self.count(rule) == 1
    }

    fn hooks_at_head(&self, chain: &str, rules: &[String]) -> bool {
        self.rules(chain).take(rules.len()).eq(rules.iter().map(String::as_str))
            && rules.iter().all(|rule| self.count(rule) == 1)
    }
}

pub(super) fn normalize(line: &str) -> String {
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
