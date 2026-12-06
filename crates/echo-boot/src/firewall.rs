use std::{fmt::Write as _, net::IpAddr, time::Duration};

use crate::{HostOps, Log, Result};

pub(crate) const WATCH: Duration = Duration::from_secs(5);
/// The phone-facing connection sign-in port (design 2026-12-02-mcp-connections.md).
/// IPv4 INPUT admits it from Wi-Fi; the bridge listens only while a sign-in waits.
pub const CONNECT_CALLBACK_PORT: u16 = 8765;
/// Egress is open (ADR 0039, 2026-12-03 amendment). The loopback OUTPUT drops
/// keep non-root local processes, such as the screen's `WebView` and the exec
/// role, off root adbd: TCP 5555 and adbd's loopback listener on 5037. They
/// head OUTPUT in this order; the release before 5037 checks only 5555 first.
const ADB_LOCAL_PORTS: [u16; 2] = [5555, 5037];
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
    let earlier = || wanted.matches_previous(&installed) || wanted.matches_legacy(&installed);
    if wanted.matches(&installed) || (!enforce && earlier()) {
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
    adb_local: [String; 2],
    transport: Vec<&'static str>,
    /// IPv4's callback port, once after the transport rules. Only `matches` and
    /// the writer insist on it, so the check admits an earlier table.
    admit: Option<String>,
}

fn connect_callback() -> String {
    format!("-A INPUT -i wlan0 -p tcp -m tcp --dport {CONNECT_CALLBACK_PORT} -j ACCEPT")
}

fn adb_local(port: u16) -> String {
    format!("-A OUTPUT -o lo -p tcp -m tcp --dport {port} -m owner ! --uid-owner 0 -j DROP")
}

impl Rules {
    fn new(family: Family) -> Self {
        let (transport, admit) = match family {
            Family::V4 => (V4_TRANSPORT, Some(connect_callback())),
            Family::V6 => (V6_TRANSPORT, None),
        };
        Self {
            adb_local: ADB_LOCAL_PORTS.map(adb_local),
            transport: [TRANSPORT, transport].concat(),
            admit,
        }
    }

    fn matches(&self, table: &Table) -> bool {
        self.inbound(table)
            && self.admit.iter().all(|rule| table.count(rule) == 1)
            && !table.mentions(LEGACY_CHAIN)
            && table.hooks_at_head("OUTPUT", &self.adb_local)
    }

    /// The tables of the releases before the 5037 drop or the callback port:
    /// open, with the 5555 drop first in OUTPUT. Only the check accepts them,
    /// so a rollback that pairs this check with such a writer keeps the roles up.
    fn matches_previous(&self, table: &Table) -> bool {
        let [first, _] = &self.adb_local;
        self.inbound(table) && !table.mentions(LEGACY_CHAIN) && table.hook_at_head("OUTPUT", first)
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
        for rule in self.admit.iter().filter(|rule| table.count(rule) != 1) {
            for _ in 0..table.count(rule) {
                let _ = writeln!(out, "-D {}", &rule[3..]);
            }
            let _ = writeln!(out, "{rule}");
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

    fn hooks_at_head(&self, chain: &str, rules: &[String]) -> bool {
        self.rules(chain).take(rules.len()).eq(rules.iter().map(String::as_str))
            && rules.iter().all(|rule| self.count(rule) == 1)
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
        let lines: Vec<_> = transaction.lines().take(9).collect();
        assert_eq!(
            lines,
            [
                "*filter",
                "-P INPUT DROP",
                "-F echo_out",
                "-D OUTPUT -j echo_out",
                "-D OUTPUT -j echo_out",
                "-X echo_out",
                "-I OUTPUT 1 -o lo -p tcp -m tcp --dport 5037 -m owner ! --uid-owner 0 -j DROP",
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
            [
                "-I OUTPUT 1 -o lo -p tcp -m tcp --dport 5037 -m owner ! --uid-owner 0 -j DROP",
                "-I OUTPUT 1 -o lo -p tcp -m tcp --dport 5555 -m owner ! --uid-owner 0 -j DROP",
            ]
        );
        let [adb, server] = rules.adb_local.each_ref().map(String::as_str);
        let installed = installed(&rules, &[adb, server]);
        assert!(rules.matches(&Table::new(&installed)));
        assert!(!rules.matches(&Table::new(&format!("{installed}-N echo_out\n"))));
    }

    /// The listing of an open table whose OUTPUT chain starts with `head`.
    fn installed(rules: &Rules, head: &[&str]) -> String {
        let mut lines = vec![INPUT_POLICY];
        lines.extend(head);
        lines.push(ADB_GUARD);
        lines.extend(&rules.transport);
        lines.extend(rules.admit.iter().map(String::as_str));
        lines.iter().flat_map(|rule| [*rule, "\n"]).collect()
    }

    #[test]
    fn firewall_admits_connect_callback_on_wlan0_only() {
        let callback = connect_callback();
        for (family, admitted) in [(Family::V4, vec![68, CONNECT_CALLBACK_PORT]), (Family::V6, vec![546])] {
            let written = Rules::new(family).transaction(&Table::new("-P INPUT ACCEPT\n"));
            let lines: Vec<_> = written.lines().collect();
            assert_eq!(lines[1], INPUT_POLICY);
            // Every port INPUT accepts outright, in order: none is Codex's listener.
            let ports: Vec<u16> = lines
                .iter()
                .filter(|l| l.starts_with("-A INPUT ") && l.ends_with("-j ACCEPT"))
                .filter_map(|l| l.split_once("--dport ")?.1.split(' ').next()?.parse().ok())
                .collect();
            assert_eq!(ports, admitted, "{written}");
            let at = lines.iter().position(|l| *l == callback);
            assert!(at > lines.iter().rposition(|l| l.contains("ESTABLISHED")) || at.is_none());
            assert_eq!(written.matches(&callback).count(), usize::from(family == Family::V4));
        }
        let rules = Rules::new(Family::V4);
        let full = installed(&rules, &rules.adb_local.each_ref().map(String::as_str));
        assert!(rules.matches(&Table::new(&full)));
        // Without it only the check accepts; the writer appends it and cuts a duplicate.
        let before = Table::new(&full.replace(&format!("{callback}\n"), ""));
        assert!(!rules.matches(&before) && rules.matches_previous(&before));
        let added = format!("DROP\n{callback}\nCOMMIT\n");
        assert!(rules.transaction(&before).ends_with(&added));
        let twice = Table::new(&format!("{full}{callback}\n"));
        assert!(!rules.matches(&twice));
        let repair = format!("DROP\n-D {0}\n-D {0}\n{callback}\nCOMMIT\n", &callback[3..]);
        assert!(rules.transaction(&twice).ends_with(&repair));
    }

    /// The target the first matching OUTPUT rule gives a TCP packet on `lo`
    /// from `uid` to `dport`; only the matches this table uses are modelled.
    fn loopback_verdict(table: &Table, uid: &str, dport: &str) -> String {
        for rule in table.rules("OUTPUT") {
            let mut tokens = rule.split(' ').skip(2);
            let (mut hit, mut negate, mut target) = (true, false, "");
            while let Some(flag) = tokens.next() {
                if flag == "!" {
                    negate = true;
                    continue;
                }
                let value = tokens.next().unwrap_or_default();
                let matched = match flag {
                    "-o" => value == "lo",
                    "--dport" => value == dport,
                    "--uid-owner" => value == uid,
                    "-j" => {
                        target = value;
                        true
                    }
                    _ => {
                        assert!(
                            matches!((flag, value), ("-p" | "-m", "tcp") | ("-m", "owner")),
                            "{rule}"
                        );
                        true
                    }
                };
                hit &= matched != std::mem::take(&mut negate);
            }
            if hit {
                return target.to_owned();
            }
        }
        "policy".to_owned()
    }

    #[test]
    fn firewall_drops_non_root_loopback_to_both_adb_ports_and_admits_root() {
        for family in [Family::V4, Family::V6] {
            let rules = Rules::new(family);
            let [adb, server] = rules.adb_local.each_ref().map(String::as_str);
            let table = Table::new(&installed(&rules, &[adb, server]));
            assert!(rules.matches(&table));
            // uid 2000 is the exec role, 9999 the bridge's `nobody`, 0 root.
            let verdicts = [("2000", "5037"), ("9999", "5037"), ("0", "5037")]
                .into_iter()
                .chain([("2000", "5555"), ("0", "5555"), ("2000", "8080")])
                .map(|(uid, port)| loopback_verdict(&table, uid, port))
                .collect::<Vec<_>>();
            assert_eq!(verdicts, ["DROP", "DROP", "ACCEPT", "DROP", "ACCEPT", "ACCEPT"]);
        }
    }

    #[test]
    fn firewall_check_alone_accepts_the_release_before_5037_and_the_writer_adds_it() {
        let rules = Rules::new(Family::V4);
        let [adb, server] = rules.adb_local.each_ref().map(String::as_str);
        let previous = Table::new(&installed(&rules, &[adb]));
        assert!(!rules.matches(&previous));
        assert!(rules.matches_previous(&previous));
        assert_eq!(loopback_verdict(&previous, "2000", "5037"), "ACCEPT");
        let transaction = rules.transaction(&previous);
        let output: Vec<_> = transaction.lines().filter(|line| line.contains(" OUTPUT ")).collect();
        assert_eq!(
            output,
            [
                "-I OUTPUT 1 -o lo -p tcp -m tcp --dport 5037 -m owner ! --uid-owner 0 -j DROP",
                "-D OUTPUT -o lo -p tcp -m tcp --dport 5555 -m owner ! --uid-owner 0 -j DROP",
                "-I OUTPUT 1 -o lo -p tcp -m tcp --dport 5555 -m owner ! --uid-owner 0 -j DROP",
            ]
        );
        for head in [&[server, adb][..], &[server][..]] {
            let table = Table::new(&installed(&rules, head));
            assert!(!rules.matches(&table) && !rules.matches_previous(&table), "{head:?}");
        }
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
