//! T1 and T3: the name's packets, and the responder on loopback with a real
//! multicast group and a port of each test's own.
use super::{ANNOUNCEMENTS, Address, PACE, Pace, Responder, join, packet, way_back::callback_id};
use std::{
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    sync::Arc,
    time::Duration,
};
use tokio::{net::UdpSocket, time::Instant};

const HERE: Ipv4Addr = Ipv4Addr::LOCALHOST;
const A: u16 = 1;
const AAAA: u16 = 28;
const IN: u16 = 1;
/// The class of a question that wants its answer alone (QU).
const ALONE: u16 = 0x8001;

/// A query with one question.
fn query(id: u8, name: &str, kind: u16, class: u16) -> Vec<u8> {
    let mut packet = vec![0, id, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    question(&mut packet, name, kind, class);
    packet
}

fn question(packet: &mut Vec<u8>, name: &str, kind: u16, class: u16) {
    for label in name.split('.') {
        packet.push(u8::try_from(label.len()).unwrap());
        packet.extend(label.as_bytes());
    }
    packet.push(0);
    packet.extend(kind.to_be_bytes());
    packet.extend(class.to_be_bytes());
}

/// The record both kinds of answer end with.
fn record(class: u16, ttl: u8, address: Ipv4Addr) -> Vec<u8> {
    let mut packet = Vec::new();
    question(&mut packet, "portos-echo.local", A, class);
    packet.extend([0, 0, 0, ttl, 0, 4]);
    packet.extend(address.octets());
    packet
}

fn group_answer(ttl: u8) -> Vec<u8> {
    [vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0], record(ALONE, ttl, HERE)].concat()
}

#[test]
fn only_a_question_for_the_names_ipv4_address_is_read() {
    let asked = |packet: &[u8]| packet::question(packet).map(|question| question.unicast);
    assert_eq!(asked(&query(1, "portos-echo.local", A, IN)), Some(false));
    assert_eq!(asked(&query(1, "PortOS-Echo.LOCAL", A, ALONE)), Some(true));
    for (name, kind, class) in [
        ("portos-echo.local", AAAA, IN),
        ("portos-echo.local", 255, IN),
        ("portos-echo.local", A, 3),
        ("other.local", A, IN),
        ("portos-echo", A, IN),
        ("x.portos-echo.local", A, IN),
        ("portos-echo.local.x", A, IN),
        ("_services._dns-sd._udp.local", 12, IN),
    ] {
        assert_eq!(asked(&query(1, name, kind, class)), None, "{name} {kind} {class}");
    }
    // Two questions, the second with its name as a pointer to the first's.
    let mut both = query(1, "portos-echo.local", AAAA, IN);
    both[5] = 2;
    both.extend([0xC0, 12, 0, 1, 0, 1]);
    assert_eq!(asked(&both), Some(false));
}

#[test]
fn malformed_packets_are_no_question() {
    let whole = query(1, "portos-echo.local", A, IN);
    for length in 0..whole.len() {
        assert_eq!(packet::question(&whole[..length]), None, "{length}");
    }
    let changed = |at: usize, byte: u8| {
        let mut packet = whole.clone();
        packet[at] = byte;
        packet::question(&packet)
    };
    // An answer, another operation, no question, and a label type nobody uses.
    for (at, byte) in [(2, 0x84), (2, 0x28), (5, 0), (12, 0x40)] {
        assert_eq!(changed(at, byte), None, "{at}");
    }
    // A name that points at itself, or forward.
    for target in [12, 14] {
        let mut looped = whole[..12].to_vec();
        looped.extend([0xC0, target, 0xC0, 12, 0, 1, 0, 1]);
        assert_eq!(packet::question(&looped), None);
    }
    let long = query(1, &["abcdefg"; 40].join("."), A, IN);
    assert_eq!(packet::question(&long), None);
}

#[test]
fn the_group_hears_one_answer_a_second_and_single_askers_ten() {
    let mut pace = Pace::default();
    let now = Instant::now();
    assert!(pace.allows(false, now) && !pace.allows(false, now));
    assert_eq!((0..20).filter(|_| pace.allows(true, now)).count(), 10);
    assert!(pace.allows(false, now + PACE) && pace.allows(true, now + PACE));
}

/// The ids Codex is known to send, also listed in the client document.
#[test]
fn callback_ids_are_codexs_own() {
    for (server, id) in [
        ("https://mcp.example.com/mcp?tenant=one", "XuuuHAzzHOni"), // lint-rules: allow-literal Codex's own test vector
        ("https://mcp.linear.app/mcp", "-zkQPH0u2sKR"), // lint-rules: allow-literal hashed only, never contacted
        ("https://mcp.stripe.com", "WDOqzugHeRjy"),     // lint-rules: allow-literal hashed only, never contacted
    ] {
        assert_eq!(callback_id(server).as_deref(), Some(id), "{server}");
    }
}

fn here() -> Address {
    Arc::new(|| Ok(HERE.to_string()))
}

/// The group on a port no other test uses, and a phone listening on it.
fn group() -> (SocketAddrV4, UdpSocket) {
    let port = std::net::UdpSocket::bind((HERE, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let group = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), port);
    (group, UdpSocket::from_std(join(group, HERE).unwrap()).unwrap())
}

/// The next answer this socket hears; its own questions are skipped.
async fn next_answer(socket: &UdpSocket) -> Vec<u8> {
    let mut packet = [0; 1500];
    loop {
        let length = socket.recv(&mut packet).await.unwrap();
        if packet[2] & 0x80 != 0 {
            return packet[..length].to_vec();
        }
    }
}

async fn heard(socket: &UdpSocket) -> Vec<u8> {
    let next = next_answer(socket);
    tokio::time::timeout(Duration::from_secs(10), next).await.unwrap()
}

/// A responder that has told the group its name, unasked, as often as it does.
async fn announced(group: SocketAddrV4, phone: &UdpSocket) -> Responder {
    tokio::time::pause();
    let responder = Responder::open(group, here()).unwrap();
    for _ in ANNOUNCEMENTS {
        assert_eq!(next_answer(phone).await, group_answer(10));
    }
    tokio::time::resume();
    responder
}

#[tokio::test]
async fn the_group_is_told_the_name_answered_and_told_when_it_goes() {
    let (group, phone) = group();
    let responder = announced(group, &phone).await;
    phone
        .send_to(&query(7, "portos-echo.local", A, IN), group)
        .await
        .unwrap();
    assert_eq!(heard(&phone).await, group_answer(10));
    responder.close().await;
    assert_eq!(heard(&phone).await, group_answer(0));
    // Dropping it is a way out too.
    drop(announced(group, &phone).await);
    assert_eq!(heard(&phone).await, group_answer(0));
}

/// A resolver with a port of its own gets its id and question back. The
/// questions before the right one get nothing, or they would arrive first.
#[tokio::test]
async fn a_plain_resolver_is_answered_alone() {
    let (group, phone) = group();
    let responder = announced(group, &phone).await;
    let plain = UdpSocket::bind(SocketAddr::from((HERE, 0))).await.unwrap();
    for packet in [
        query(1, "other.local", A, IN),
        query(2, "portos-echo.local", AAAA, IN),
        vec![0x7F; 40],
        vec![0; 1501],
        query(9, "portos-echo.local", A, IN),
    ] {
        plain.send_to(&packet, group).await.unwrap();
    }
    let mut expected = vec![0, 9, 0x84, 0, 0, 1, 0, 1, 0, 0, 0, 0];
    question(&mut expected, "portos-echo.local", A, IN);
    expected.extend(record(IN, 10, HERE));
    assert_eq!(heard(&plain).await, expected);
    // The group heard only the goodbye.
    responder.close().await;
    assert_eq!(heard(&phone).await, group_answer(0));
}

#[tokio::test]
async fn a_port_held_by_another_program_is_refused_and_a_closed_one_is_free() {
    let (group, phone) = group();
    drop(phone);
    let held = std::net::UdpSocket::bind(group).unwrap();
    assert!(Responder::open(group, here()).is_err());
    drop(held);
    let responder = Responder::open(group, here()).unwrap();
    assert!(std::net::UdpSocket::bind(group).is_err());
    responder.close().await;
    assert!(std::net::UdpSocket::bind(group).is_ok());
    // Without a Wi-Fi address there is nothing to answer.
    let nowhere: Address = Arc::new(|| Err(crate::Error::Unavailable));
    assert!(Responder::open(group, nowhere).is_err());
}
