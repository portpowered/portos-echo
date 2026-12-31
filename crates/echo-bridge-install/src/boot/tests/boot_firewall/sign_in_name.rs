//! T3: the fixed sign-in name's port, opened and closed by the kernel's socket
//! list alone (ADR 0039, 2026-12-24 amendment).
use super::{
    FAMILIES, Fake, FilterFixture, GOLDEN4, Mode, RESTORE4, RESTORE6, Release, assert_t3, canonical, check, execute,
    pr436, resolvers,
};

const NAME: &str = "-A INPUT -d 224.0.0.251/32 -i wlan0 -p udp -m udp --dport 5353 -j ACCEPT"; // lint-rules: allow-literal the multicast DNS group, compared only
const HEADER: &str =
    "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";
/// Android's own responder (uid 1020), on every address and on the group.
const MDNSD: &str = concat!(
    "  70: 00000000:14E9 00000000:0000 07 00000000:00000000 00:00000000 00000000  1020        0 11111 2 0 0\n", // lint-rules: allow-literal synthetic proc UDP table row
    "  71: FB0000E0:14E9 00000000:0000 07 00000000:00000000 00:00000000 00000000  1020        0 11112 2 0 0\n", // lint-rules: allow-literal synthetic proc UDP table row
);
/// The bridge (uid 9999) on the port next to it, and on the port itself.
const BRIDGE_ELSEWHERE: &str =
    "  72: FB0000E0:14EA 00000000:0000 07 00000000:00000000 00:00000000 00000000  9999        0 22222 2 0 0\n"; // lint-rules: allow-literal synthetic proc UDP table row
const BRIDGE: &str =
    "  71: FB0000E0:14E9 00000000:0000 07 00000000:00000000 00:00000000 00000000  9999        0 22223 2 0 0\n"; // lint-rules: allow-literal synthetic proc UDP table row

fn open_rules(fixture: &FilterFixture) -> usize {
    fixture.read("iptables").lines().filter(|line| *line == NAME).count()
}

/// Each event runs just before its tick, so it reads what the tick before left.
#[test]
fn boot_firewall_opens_the_sign_in_name_only_while_the_bridge_holds_its_port() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join("selection.json");
    let mut host = Fake::new(&journal, 25_100);
    let mut fixture = FilterFixture::new(dir.path());
    fixture.events = vec![
        (5000, |fixture| {
            // The socket list could not be read, and the firewall is ready.
            assert_eq!(open_rules(fixture), 0);
            assert_t3(&fixture.read("iptables"));
            fixture.write("proc/net/udp", &format!("{HEADER}{MDNSD}{BRIDGE_ELSEWHERE}"));
        }),
        (10_000, |fixture| {
            assert_eq!(open_rules(fixture), 0);
            fixture.write("proc/net/udp", &format!("{HEADER}{MDNSD}{BRIDGE}"));
        }),
        (15_000, |fixture| assert_eq!(open_rules(fixture), 1)),
        (20_000, |fixture| {
            assert_eq!(open_rules(fixture), 1);
            fixture.write("proc/net/udp", &format!("{HEADER}{MDNSD}"));
        }),
    ];
    host.firewall = Some(fixture);

    execute(Mode::Firewall, &mut host).unwrap();

    let fixture = host.firewall.unwrap();
    assert_eq!(canonical(&fixture.read("iptables")), canonical(GOLDEN4));
    // One write opens it and one closes it; IPv6 never changes.
    assert_eq!(
        fixture.restores(),
        [
            format!("0 {RESTORE4}"),
            format!("0 {RESTORE6}"),
            format!("10000 {RESTORE4}"),
            format!("20000 {RESTORE4}")
        ]
    );
    assert_eq!(host.logs, ["firewall ready"]);
}

/// The check runs between two ticks of the writer, and an update or a rollback
/// pairs it with another release: with the rule or without it, the roles start.
#[test]
fn boot_firewall_checks_of_both_releases_accept_the_open_sign_in_name() {
    for name in ["", NAME] {
        let dir = tempfile::tempdir().unwrap();
        let fixture = FilterFixture::new(dir.path());
        let golden = [GOLDEN4, super::GOLDEN6];
        for ((family, table), golden) in FAMILIES.into_iter().zip(golden) {
            let extra = if table == "iptables" { name } else { "" };
            fixture.write(table, format!("{golden}{extra}").trim_end());
            assert!(pr436::accepts(&fixture.read(table), family, &resolvers()));
        }
        assert!(check(dir.path(), Release::Open, fixture));
    }
}
