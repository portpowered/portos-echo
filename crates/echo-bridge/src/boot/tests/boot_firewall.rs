//! T3 controlled firewall commands through the Android I/O adapter.

use std::{net::IpAddr, path::Path};

use echo_boot::{Family, Role};

use super::{
    fake::Fake,
    filter_fixture::{FilterFixture, GOLDEN4, GOLDEN6, STOCK, golden},
    fixture_result,
};
use crate::boot::{Mode, execute};

const RESTORE4: &str = "iptables-restore -w --noflush";
const RESTORE6: &str = "ip6tables-restore -w --noflush";
const STOCK_RULE: &str = "-A stock_net -o wlan0 -j RETURN";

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
fn boot_firewall_repairs_stock_flush_at_five_seconds_and_replaces_dns_exceptions() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join("selection.json");
    let mut host = Fake::new(&journal, 10100);
    host.samples = vec![4999, 9999];
    let mut fixture = FilterFixture::new(dir.path());
    fixture.events = vec![(4999, flush), (9999, renew)];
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
    let expected = GOLDEN4.replace("192.0.2.53", "198.51.100.53").replace(
        "-A OUTPUT -j echo_out\n",
        "-A OUTPUT -j echo_out\n-A OUTPUT -j stock_net\n",
    );
    let expected = format!("{expected}-N stock_net\n{STOCK_RULE}\n");
    assert_eq!(canonical(&fixture.read("iptables")), canonical(&expected));
    assert_eq!(canonical(&fixture.read("ip6tables")), canonical(GOLDEN6));
    assert_eq!(host.logs, ["firewall ready"]);
}

fn flush(fixture: &FilterFixture) {
    let listing = format!("{STOCK}-N stock_net\n{STOCK_RULE}\n");
    fixture.write("iptables", &listing);
    assert_eq!(fixture.restores(), [format!("0 {RESTORE4}"), format!("0 {RESTORE6}")]);
}

fn renew(fixture: &FilterFixture) {
    assert_eq!(
        fixture.restores(),
        [
            format!("0 {RESTORE4}"),
            format!("0 {RESTORE6}"),
            format!("5000 {RESTORE4}")
        ]
    );
    let listing = fixture.read("iptables").replace(
        "-A OUTPUT -j echo_out\n",
        "-A OUTPUT -j stock_net\n-A OUTPUT -j echo_out\n-A OUTPUT -j echo_out\n",
    );
    fixture.write("iptables", &listing);
    fixture.write(
        "resolvers",
        "[dhcp.wlan0.dns1]: [198.51.100.53]\n[net.dns2]: [2001:db8::53]\n",
    );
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
fn boot_firewall_installs_baseline_rules_when_the_resolver_read_fails() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join("selection.json");
    let mut host = Fake::new(&journal, 5100);
    let mut fixture = FilterFixture::new(dir.path());
    fixture.write("resolvers.fail", "");
    fixture.events.push((4999, |fixture| {
        for (table, golden) in [("iptables", GOLDEN4), ("ip6tables", GOLDEN6)] {
            let expected: Vec<_> = canonical(golden)
                .into_iter()
                .filter(|rule| !rule.contains("--dport 53 "))
                .collect();
            assert_eq!(canonical(&fixture.read(table)), expected);
        }
        fixture.remove("resolvers.fail");
    }));
    host.firewall = Some(fixture);

    execute(Mode::Firewall, &mut host).unwrap();

    let fixture = host.firewall.unwrap();
    assert_eq!(canonical(&fixture.read("iptables")), canonical(GOLDEN4));
    assert_eq!(canonical(&fixture.read("ip6tables")), canonical(GOLDEN6));
    assert_eq!(
        fixture.restores(),
        [
            format!("0 {RESTORE4}"),
            format!("0 {RESTORE6}"),
            format!("5000 {RESTORE4}"),
            format!("5000 {RESTORE6}")
        ]
    );
    assert_eq!(
        host.logs,
        ["firewall unhealthy: read Android resolver properties", "firewall ready"]
    );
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
    assert_eq!(host.firewall.unwrap().restores(), Vec::<String>::new());
}

fn canonical(listing: &str) -> Vec<&str> {
    let mut lines: Vec<_> = listing.lines().collect();
    lines.sort_by_key(|line| line.split_whitespace().take(2).collect::<Vec<_>>());
    lines
}

/// The da44354a release's writer and checker, kept as a frozen fixture.
#[path = "releases/da44354a.rs"]
mod da44354a;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Release {
    /// da44354a: writes the `echo_out` egress lock and accepts only it.
    Da44354a,
    /// This release: writes the same lock and also accepts the open-egress table.
    AcceptsOpen,
}

const FAMILIES: [(Family, &str); 2] = [(Family::V4, "iptables"), (Family::V6, "ip6tables")];
const OPEN_ADB: &str = "-A OUTPUT -o lo -p tcp -m tcp --dport 5555 -m owner ! --uid-owner 0 -j DROP";

/// T3, the update and rollback overlap (ADR 0039): init restarts the firewall
/// writer and the supervisor from whichever `bin/boot` is installed, so either
/// release's writer can meet either release's checker. Each writer starts from
/// the open-egress table, which a rollback from the next release leaves behind.
#[test]
fn boot_firewall_writer_and_checker_pairings_across_an_update_or_rollback() {
    let mut verdicts = Vec::new();
    for writer in [Release::Da44354a, Release::AcceptsOpen] {
        for checker in [Release::Da44354a, Release::AcceptsOpen] {
            let dir = tempfile::tempdir().unwrap();
            let fixture = FilterFixture::new(dir.path());
            open(&fixture);
            let fixture = write(dir.path(), writer, fixture);
            for (_, table) in FAMILIES {
                assert!(
                    fixture.read(table).contains("-A echo_out -j DROP"),
                    "{writer:?} locks egress"
                );
            }
            verdicts.push((writer, checker, check(dir.path(), checker, fixture)));
        }
    }
    assert_eq!(
        verdicts,
        [
            (Release::Da44354a, Release::Da44354a, true),
            (Release::Da44354a, Release::AcceptsOpen, true),
            (Release::AcceptsOpen, Release::Da44354a, true),
            (Release::AcceptsOpen, Release::AcceptsOpen, true),
        ]
    );
}

/// T3: this release's supervisor admits the next release's open-egress table
/// without writing, so that release's writer can run beside it. The da44354a
/// checker rejects the table, which is why the open writer ships only over a
/// release like this one (ADR 0039, two-step rule).
#[test]
fn boot_firewall_check_admits_the_open_egress_table_of_the_next_release() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = FilterFixture::new(dir.path());
    open(&fixture);
    for (family, table) in FAMILIES {
        assert!(!da44354a::accepts(&fixture.read(table), family, &resolvers()));
    }
    assert!(check(dir.path(), Release::AcceptsOpen, fixture));
}

/// The next release's open-egress table: the goldens without `echo_out`, and
/// the root-only adb drop as the first OUTPUT rule.
fn open(fixture: &FilterFixture) {
    for (family, table) in FAMILIES {
        let mut lines: Vec<_> = golden(family)
            .lines()
            .filter(|line| !line.contains("echo_out"))
            .collect();
        lines.insert(2, OPEN_ADB);
        fixture.write(table, &(lines.join("\n") + "\n"));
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
        Release::Da44354a => {
            for (family, table) in FAMILIES {
                let listing = fixture.read(table);
                if !da44354a::accepts(&listing, family, &resolvers()) {
                    let transaction = da44354a::transaction(&listing, family, &resolvers());
                    fixture_result(fixture.io.restore(&fixture.runtime, family, &transaction));
                }
                assert!(da44354a::accepts(&fixture.read(table), family, &resolvers()));
            }
            fixture
        }
        Release::AcceptsOpen => {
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
        Release::Da44354a => FAMILIES
            .iter()
            .all(|&(family, table)| da44354a::accepts(&fixture.read(table), family, &resolvers())),
        Release::AcceptsOpen => {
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
