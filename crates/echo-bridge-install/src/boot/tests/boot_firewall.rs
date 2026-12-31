//! T3 controlled firewall commands through the Android I/O adapter.

use std::{fmt::Write as _, net::IpAddr, path::Path};

use echo_boot::{Family, Role, firewall::CONNECT_CALLBACK_PORT};

use super::{
    fake::Fake,
    filter_fixture::{FilterFixture, GOLDEN4, GOLDEN6, STOCK},
    fixture_result,
};
use crate::boot::{Mode, execute};

const RESTORE4: &str = "iptables-restore -w --noflush";
const RESTORE6: &str = "ip6tables-restore -w --noflush";
const STOCK_RULE: &str = "-A stock_net -o wlan0 -j RETURN";
const LOCAL_ADB: &str = "-A OUTPUT -o lo -p tcp -m tcp --dport 5555 -m owner ! --uid-owner 0 -j DROP\n";
/// adbd's loopback listener: root-only like 5555, and second in OUTPUT.
const SERVER_ADB: &str = "-A OUTPUT -o lo -p tcp -m tcp --dport 5037 -m owner ! --uid-owner 0 -j DROP\n";
const ADB_GUARD: &str = "-A INPUT ! -i lo -p tcp -m tcp --dport 5555 -j DROP";

#[test]
fn boot_firewall_matches_athena_golden_and_closes_network_adb() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join("selection.json");
    let mut host = Fake::new(&journal, 5100);
    let fixture = FilterFixture::new(dir.path());
    fixture.write("adb-port", "5555");
    fixture.write(
        "proc/net/tcp6",
        " 0: 00000000000000000000000000000000:15B3 00000000:0000 0A\n", // lint-rules: allow-literal synthetic proc TCP table row
    );
    host.firewall = Some(fixture);

    execute(Mode::Firewall, &mut host).unwrap();

    let fixture = host.firewall.unwrap();
    assert_eq!(canonical(&fixture.read("iptables")), canonical(GOLDEN4));
    assert_eq!(canonical(&fixture.read("ip6tables")), canonical(GOLDEN6));
    assert_t3(&fixture.read("iptables"));
    assert_t3(&fixture.read("ip6tables"));
    assert_eq!(fixture.restores(), [format!("0 {RESTORE4}"), format!("0 {RESTORE6}")]);
    assert_eq!(
        fixture
            .read("commands")
            .lines()
            .filter(|l| l.contains("setprop"))
            .collect::<Vec<_>>(),
        ["0 setprop service.adb.tcp.port 0", "0 setprop ctl.restart adbd"]
    );
    assert_eq!(fixture.read("adb-port"), "0");
    assert_eq!(fixture.read("proc/net/tcp6"), "");
    assert_eq!(host.logs, ["firewall ready"]);
}

#[test]
fn boot_firewall_replaces_the_legacy_egress_chain_left_by_an_earlier_boot() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join("selection.json");
    let mut host = Fake::new(&journal, 5100);
    let fixture = FilterFixture::new(dir.path());
    let lan4 = ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "169.254.0.0/16"];
    fixture.write("iptables", &legacy(GOLDEN4, &lan4, Some("192.0.2.53/32")));
    fixture.write("ip6tables", &legacy(GOLDEN6, &["fe80::/10", "fc00::/7"], None));
    host.firewall = Some(fixture);

    execute(Mode::Firewall, &mut host).unwrap();

    // The restore is --noflush, so it replaces nothing it does not name: one
    // transaction per family flushes, unhooks and deletes the old chain.
    let fixture = host.firewall.unwrap();
    assert_eq!(fixture.restores(), [format!("0 {RESTORE4}"), format!("0 {RESTORE6}")]);
    assert_eq!(canonical(&fixture.read("iptables")), canonical(GOLDEN4));
    assert_eq!(canonical(&fixture.read("ip6tables")), canonical(GOLDEN6));
    assert_t3(&fixture.read("iptables"));
    assert_t3(&fixture.read("ip6tables"));
    assert_eq!(host.logs, ["firewall ready"]);
}

/// T3: the release before the 5037 drop wrote only the 5555 drop, and no
/// callback port. Across a rollback this check admits that table without
/// writing; this writer adds the 5037 drop second in OUTPUT and the IPv4
/// callback accept.
#[test]
fn boot_firewall_check_admits_the_table_before_5037_and_the_writer_adds_the_drop() {
    let previous = |golden: &str| {
        let listing = golden.replace(SERVER_ADB, "").replace(&format!("{}\n", callback()), "");
        assert_ne!(listing, golden);
        listing
    };
    let mut done = Vec::new();
    for mode in [Mode::Run, Mode::Firewall] {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("selection.json");
        let mut host = Fake::new(&journal, 100);
        let fixture = FilterFixture::new(dir.path());
        fixture.write("iptables", &previous(GOLDEN4));
        fixture.write("ip6tables", &previous(GOLDEN6));
        host.firewall = Some(fixture);

        execute(mode, &mut host).unwrap();

        let fixture = host.firewall.take().unwrap();
        done.push((host.times(Role::Device), fixture.restores()));
        if matches!(mode, Mode::Firewall) {
            assert_eq!(canonical(&fixture.read("iptables")), canonical(GOLDEN4));
            assert_eq!(canonical(&fixture.read("ip6tables")), canonical(GOLDEN6));
            assert_t3(&fixture.read("iptables"));
            assert_t3(&fixture.read("ip6tables"));
        }
    }
    assert_eq!(
        done,
        [
            (vec![0_u64], Vec::<String>::new()),
            (
                Vec::<u64>::new(),
                vec![format!("0 {RESTORE4}"), format!("0 {RESTORE6}")]
            )
        ]
    );
}

/// The listing an earlier boot's egress lock left: `echo_out` first in OUTPUT,
/// admitting only loopback, the LAN, DNS and gid 3990.
fn legacy(golden: &str, lan: &[&str], dns: Option<&str>) -> String {
    let mut chain = String::from("-N echo_out\n-A OUTPUT -j echo_out\n");
    chain.push_str("-A echo_out -p tcp -m tcp --dport 5555 -m owner ! --uid-owner 0 -j DROP\n");
    chain.push_str("-A echo_out -o lo -j RETURN\n");
    for range in lan {
        let _ = writeln!(chain, "-A echo_out -d {range} -j RETURN");
    }
    if let Some(resolver) = dns {
        for protocol in ["udp", "tcp"] {
            let _ = writeln!(
                chain,
                "-A echo_out -d {resolver} -p {protocol} -m {protocol} --dport 53 -j RETURN"
            );
        }
    }
    chain.push_str("-A echo_out -m owner --gid-owner 3990 -j RETURN\n-A echo_out -j DROP\n");
    let listing = golden.replace(&format!("{LOCAL_ADB}{SERVER_ADB}"), &chain);
    assert_ne!(listing, golden);
    listing
}

/// The one new inbound port: the connection sign-in callback (IPv4 only).
fn callback() -> String {
    format!("-A INPUT -i wlan0 -p tcp -m tcp --dport {CONNECT_CALLBACK_PORT} -j ACCEPT")
}

/// T3 of design 2026-12-02-a2ui-screen.md 6.1: no egress lock and every inbound
/// guard. A2 has no `hassmic_in` chain of its own: Wyoming is a local socket and
/// the INPUT policy admits nothing new from Wi-Fi but the IPv4 callback port
/// (design 2026-12-02-mcp-connections.md), which this checks instead.
fn assert_t3(listing: &str) {
    assert!(!listing.contains("echo_out"), "{listing}");
    let lines: Vec<_> = listing.lines().collect();
    let output_drops: Vec<_> = lines
        .iter()
        .filter(|l| l.starts_with("-A OUTPUT ") && l.ends_with("-j DROP"))
        .copied()
        .collect();
    assert_eq!(output_drops, [LOCAL_ADB.trim_end(), SERVER_ADB.trim_end()]);
    let output_head: Vec<_> = lines
        .iter()
        .filter(|l| l.starts_with("-A OUTPUT "))
        .take(2)
        .copied()
        .collect();
    assert_eq!(output_head, output_drops, "the adb drops head OUTPUT");
    assert!(lines.contains(&"-A OUTPUT -o wlan0 -j ACCEPT"), "{listing}");
    assert!(lines.contains(&"-P INPUT DROP"), "{listing}");
    assert!(lines.contains(&ADB_GUARD), "{listing}");
    let new_inbound: Vec<_> = lines
        .iter()
        .filter(|l| l.starts_with("-A INPUT ") && l.contains("-i wlan0 ") && l.ends_with("-j ACCEPT"))
        .filter(|l| {
            !l.contains("--state RELATED,ESTABLISHED") && !l.contains("--dport 68 ") && !l.contains("--dport 546 ")
        })
        .map(|l| (*l).to_owned())
        .collect();
    let v4 = lines.iter().any(|l| l.contains("-p icmp "));
    let expected = if v4 { vec![callback()] } else { Vec::new() };
    assert_eq!(new_inbound, expected, "{listing}");
}

#[test]
fn boot_firewall_repairs_stock_flush_and_head_drift_on_five_second_ticks() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join("selection.json");
    let mut host = Fake::new(&journal, 10100);
    host.samples = vec![4999, 9999];
    let mut fixture = FilterFixture::new(dir.path());
    fixture.events = vec![(4999, flush), (9999, drift)];
    host.firewall = Some(fixture);

    execute(Mode::Firewall, &mut host).unwrap();

    let fixture = host.firewall.unwrap();
    assert_eq!(
        fixture.restores(),
        [
            format!("0 {RESTORE4}"),
            format!("0 {RESTORE6}"),
            format!("5000 {RESTORE4}"),
            format!("10000 {RESTORE4}")
        ]
    );
    let expected = GOLDEN4.replace(SERVER_ADB, &format!("{SERVER_ADB}-A OUTPUT -j stock_net\n"));
    let expected = format!("{expected}-N stock_net\n{STOCK_RULE}\n");
    assert_eq!(canonical(&fixture.read("iptables")), canonical(&expected));
    assert_eq!(canonical(&fixture.read("ip6tables")), canonical(GOLDEN6));
    assert_t3(&fixture.read("iptables"));
    assert_eq!(host.logs, ["firewall ready"]);
}

fn flush(fixture: &FilterFixture) {
    let listing = format!("{STOCK}-N stock_net\n{STOCK_RULE}\n");
    fixture.write("iptables", &listing);
    assert_eq!(fixture.restores(), [format!("0 {RESTORE4}"), format!("0 {RESTORE6}")]);
}

fn drift(fixture: &FilterFixture) {
    assert_eq!(
        fixture.restores(),
        [
            format!("0 {RESTORE4}"),
            format!("0 {RESTORE6}"),
            format!("5000 {RESTORE4}")
        ]
    );
    let listing = fixture
        .read("iptables")
        .replace(LOCAL_ADB, &format!("-A OUTPUT -j stock_net\n{LOCAL_ADB}{LOCAL_ADB}"));
    fixture.write("iptables", &listing);
}

#[test]
fn boot_firewall_missing_ipv6_filter_disables_all_current_and_new_interfaces() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join("selection.json");
    let mut host = Fake::new(&journal, 5100);
    let mut fixture = FilterFixture::new(dir.path());
    fixture.remove("bin/ip6tables");
    for iface in ["all", "default", "lo", "wlan0"] {
        fixture.interface(iface, "0\n");
    }
    fixture.events.push((5000, |fixture| {
        assert_eq!(fixture.disabled("default"), "1\n");
        fixture.interface("eth0", "0\n");
    }));
    host.firewall = Some(fixture);

    execute(Mode::Firewall, &mut host).unwrap();

    let fixture = host.firewall.unwrap();
    assert_eq!(fixture.restores(), [format!("0 {RESTORE4}")]);
    for iface in ["all", "default", "lo", "wlan0", "eth0"] {
        assert_eq!(fixture.disabled(iface), "1\n");
    }
    assert_eq!(host.logs, ["firewall ready"]);
}

#[test]
fn boot_firewall_retries_installed_tool_failures_without_disabling_ipv6() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join("selection.json");
    let mut host = Fake::new(&journal, 10100);
    let mut fixture = FilterFixture::new(dir.path());
    fixture.interface("default", "0\n");
    fixture.write("ip6tables.fail", "");
    fixture.write("ip6tables-restore.fail", "");
    fixture.events = vec![
        (5000, |fixture| fixture.remove("ip6tables.fail")),
        (10000, |fixture| fixture.remove("ip6tables-restore.fail")),
    ];
    host.firewall = Some(fixture);

    execute(Mode::Firewall, &mut host).unwrap();

    let fixture = host.firewall.unwrap();
    assert_eq!(fixture.disabled("default"), "0\n");
    assert_eq!(
        fixture.restores(),
        [
            format!("0 {RESTORE4}"),
            format!("5000 {RESTORE6}"),
            format!("10000 {RESTORE6}")
        ]
    );
    assert_eq!(canonical(&fixture.read("ip6tables")), canonical(GOLDEN6));
    assert_eq!(
        host.logs,
        [
            "firewall unhealthy: list IPv6 filter",
            "firewall unhealthy: restore IPv6 filter",
            "firewall ready"
        ]
    );
}

#[test]
fn boot_firewall_watcher_neither_reads_nor_waits_for_resolvers() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join("selection.json");
    let mut host = Fake::new(&journal, 5100);
    let fixture = FilterFixture::new(dir.path());
    fixture.write("resolvers.fail", "");
    host.firewall = Some(fixture);

    execute(Mode::Firewall, &mut host).unwrap();

    let fixture = host.firewall.unwrap();
    assert_eq!(canonical(&fixture.read("iptables")), canonical(GOLDEN4));
    assert_eq!(canonical(&fixture.read("ip6tables")), canonical(GOLDEN6));
    assert_eq!(fixture.restores(), [format!("0 {RESTORE4}"), format!("0 {RESTORE6}")]);
    let commands = fixture.read("commands");
    let reads: Vec<_> = commands.lines().filter(|l| l.ends_with(" getprop")).collect();
    assert_eq!(reads, Vec::<&str>::new());
    assert_eq!(host.logs, ["firewall ready"]);
}

#[test]
fn boot_firewall_run_withholds_both_roles_until_live_protection_is_confirmed() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join("selection.json");
    let mut host = Fake::new(&journal, 5100);
    let mut fixture = FilterFixture::new(dir.path());
    fixture.write("iptables", GOLDEN4);
    fixture
        .events
        .push((5000, |fixture| fixture.write("ip6tables", GOLDEN6)));
    host.firewall = Some(fixture);

    execute(Mode::Run, &mut host).unwrap();

    assert_eq!(host.times(Role::Device), [5000]);
    assert_eq!(host.times(Role::Core), [5000]);
    assert_eq!(host.acks, [(5000, false)]);
    assert_eq!(host.logs[0], "firewall unhealthy: IPv6 firewall unconfirmed");
    let fixture = host.firewall.unwrap();
    assert_eq!(fixture.restores(), Vec::<String>::new());
    // The check still reads the resolvers first: Android keeps the read as its
    // first Wi-Fi sample, so core is admitted without a settle delay.
    assert_eq!(fixture.read("commands").lines().next(), Some("0 getprop"));
}

fn canonical(listing: &str) -> Vec<&str> {
    let mut lines: Vec<_> = listing.lines().collect();
    lines.sort_by_key(|line| line.split_whitespace().take(2).collect::<Vec<_>>());
    lines
}

mod sign_in_name;

/// The writers and checkers of the two earlier releases, kept as frozen fixtures.
#[path = "releases/da44354a.rs"]
mod da44354a;
#[path = "releases/pr436.rs"]
mod pr436;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Release {
    /// #436: writes the `echo_out` lock and also accepts the open table.
    AcceptsOpen,
    /// This release: writes the open table and also accepts the lock.
    Open,
}

const FAMILIES: [(Family, &str); 2] = [(Family::V4, "iptables"), (Family::V6, "ip6tables")];

/// T3, the update and rollback overlap (ADR 0039): init restarts the firewall
/// writer and the supervisor from whichever `bin/boot` is installed, so either
/// release's writer can meet the previous slot's checker on a device the other
/// release last wrote. By the two-step rule that slot holds #436 or later.
#[test]
fn boot_firewall_writer_and_checker_pairings_across_an_update_or_rollback() {
    let mut verdicts = Vec::new();
    for writer in [Release::AcceptsOpen, Release::Open] {
        for checker in [Release::AcceptsOpen, Release::Open] {
            let dir = tempfile::tempdir().unwrap();
            let other = if writer == Release::Open {
                Release::AcceptsOpen
            } else {
                Release::Open
            };
            let fixture = write(dir.path(), other, FilterFixture::new(dir.path()));
            let fixture = write(dir.path(), writer, fixture);
            let locked = fixture.read("iptables").contains("-A echo_out -j DROP");
            assert_eq!(locked, writer == Release::AcceptsOpen, "{writer:?} writer egress");
            verdicts.push((writer, checker, check(dir.path(), checker, fixture)));
        }
    }
    assert_eq!(
        verdicts,
        [
            (Release::AcceptsOpen, Release::AcceptsOpen, true),
            (Release::AcceptsOpen, Release::Open, true),
            (Release::Open, Release::AcceptsOpen, true),
            (Release::Open, Release::Open, true),
        ]
    );

    // Documented, not a supported path: the da44354a checker demands
    // `-A echo_out -j DROP` last in a chain every OUTPUT packet enters first, so
    // it rejects this writer's table. The two-step rule (ADR 0039) keeps this
    // release from ever replacing da44354a directly.
    let dir = tempfile::tempdir().unwrap();
    let fixture = write(dir.path(), Release::Open, FilterFixture::new(dir.path()));
    for (family, table) in FAMILIES {
        assert!(!da44354a::accepts(&fixture.read(table), family, &resolvers()));
    }
}

fn resolvers() -> [IpAddr; 2] {
    [
        IpAddr::from([192, 0, 2, 53]),
        IpAddr::from([0x2001, 0xdb8, 0, 0, 0, 0, 0, 0x53]),
    ]
}

fn write(dir: &Path, release: Release, fixture: FilterFixture) -> FilterFixture {
    match release {
        Release::AcceptsOpen => {
            for (family, table) in FAMILIES {
                let listing = fixture.read(table);
                if let Some(transaction) = pr436::transaction(&listing, family, &resolvers()) {
                    // #436 left the da44354a writer unchanged.
                    assert_eq!(transaction, da44354a::transaction(&listing, family, &resolvers()));
                    fixture_result(fixture.io.restore(&fixture.runtime, family, &transaction));
                }
                assert_eq!(pr436::transaction(&fixture.read(table), family, &resolvers()), None);
            }
            fixture
        }
        Release::Open => {
            let journal = dir.join("writer.json");
            let mut host = Fake::new(&journal, 100);
            host.firewall = Some(fixture);
            fixture_result(execute(Mode::Firewall, &mut host));
            assert_eq!(host.logs, ["firewall ready"]);
            fixture_result(host.firewall.ok_or("no fixture"))
        }
    }
}

fn check(dir: &Path, release: Release, fixture: FilterFixture) -> bool {
    match release {
        Release::AcceptsOpen => FAMILIES
            .iter()
            .all(|&(family, table)| pr436::accepts(&fixture.read(table), family, &resolvers())),
        Release::Open => {
            let journal = dir.join("checker.json");
            let restores = fixture.restores();
            let mut host = Fake::new(&journal, 100);
            host.firewall = Some(fixture);
            fixture_result(execute(Mode::Run, &mut host));
            assert_eq!(
                host.firewall.as_ref().map(FilterFixture::restores),
                Some(restores),
                "the check never writes"
            );
            host.times(Role::Device) == [0]
        }
    }
}
