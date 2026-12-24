//! T1: the wanted table against listings, without iptables.
use super::{CONNECT_CALLBACK_PORT, Family, table::*};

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
    let transaction = rules.transaction(&legacy, false);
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
    let transaction = rules.transaction(&Table::new("-P INPUT ACCEPT\n-P OUTPUT DROP\n"), false);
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
        let written = Rules::new(family).transaction(&Table::new("-P INPUT ACCEPT\n"), false);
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
    assert!(rules.transaction(&before, false).ends_with(&added));
    let twice = Table::new(&format!("{full}{callback}\n"));
    assert!(!rules.matches(&twice));
    let repair = format!("DROP\n-D {0}\n-D {0}\n{callback}\nCOMMIT\n", &callback[3..]);
    assert!(rules.transaction(&twice, false).ends_with(&repair));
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
    let transaction = rules.transaction(&previous, false);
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

#[test]
fn firewall_opens_the_sign_in_name_once_while_it_waits_and_no_check_minds() {
    let rules = Rules::new(Family::V4);
    let name = sign_in_name();
    let closed = installed(&rules, &rules.adb_local.each_ref().map(String::as_str));
    let open = format!("{closed}{name}\n");
    let twice = format!("{open}{name}\n");
    let remove = format!("-D {}\n", &name[3..]);
    // Each table as (listing, the name waits, what the writer adds before COMMIT).
    for (listing, waits, repair) in [
        (&closed, false, None),
        (&closed, true, Some(format!("DROP\n{name}\n"))),
        (&open, true, None),
        (&open, false, Some(format!("DROP\n{remove}"))),
        (&twice, true, Some(format!("DROP\n{remove}{remove}{name}\n"))),
    ] {
        let table = Table::new(listing);
        assert!(rules.matches(&table) && rules.matches_previous(&table));
        assert_eq!(rules.settled(&table, waits), repair.is_none());
        if let Some(repair) = repair {
            let written = rules.transaction(&table, waits);
            assert!(written.ends_with(&format!("{repair}COMMIT\n")), "{written}");
        }
    }
    let v6 = Rules::new(Family::V6);
    let written = v6.transaction(&Table::new("-P INPUT ACCEPT\n"), true);
    assert!(!written.contains("5353"), "{written}");
}
