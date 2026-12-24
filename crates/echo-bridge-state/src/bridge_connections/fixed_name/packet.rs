//! The one multicast DNS question the Echo answers, and its answer (RFC 6762).
//! Everything else, malformed packets included, reads as no question.
use std::net::Ipv4Addr;

/// The fixed sign-in name. Two Echos clash only while both wait for a phone.
pub(crate) const HOST: &str = "portos-echo.local";
/// Seconds an answer may be kept: a sign-in lasts minutes. 10 is also the most
/// a one-shot resolver may be given (RFC 6762, section 6.7).
pub(super) const TTL: u32 = 10;
/// Questions read from one packet; a phone asks one or two.
const QUESTIONS: u16 = 32;
const NAME_BYTES: usize = 255;
const HEADER: usize = 12;
const TYPE_A: u16 = 1;
const CLASS_IN: u16 = 1;
/// In a question the asker wants a unicast answer; in an answer, the record
/// replaces what the asker holds.
const TOP_BIT: u16 = 0x8000;

/// A question for the name's IPv4 address.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Question {
    id: [u8; 2],
    /// The asker wants the answer for itself alone (the QU bit).
    pub(super) unicast: bool,
}

/// The question for the Echo's address in `packet`, if it holds one.
pub(super) fn question(packet: &[u8]) -> Option<Question> {
    // A standard query: no answer, no other operation.
    if word(packet, 2)? & 0xF800 != 0 {
        return None;
    }
    let mut at = HEADER;
    for _ in 0..word(packet, 4)?.min(QUESTIONS) {
        let (ours, end) = name(packet, at)?;
        let (kind, class) = (word(packet, end)?, word(packet, end + 2)?);
        if ours && kind == TYPE_A && class & !TOP_BIT == CLASS_IN {
            return Some(Question {
                id: [packet[0], packet[1]],
                unicast: class & TOP_BIT != 0,
            });
        }
        at = end + 4;
    }
    None
}

/// The answer to a multicast DNS resolver. A lifetime of zero takes it back.
pub(super) fn answer(address: Ipv4Addr, ttl: u32) -> Vec<u8> {
    let mut packet = header([0, 0], 0);
    record(&mut packet, CLASS_IN | TOP_BIT, address, ttl);
    packet
}

/// The answer to a plain DNS resolver, one that asked from a port of its own:
/// it gets its id and question back, and no top bit (RFC 6762, section 6.7).
pub(super) fn plain_answer(question: &Question, address: Ipv4Addr) -> Vec<u8> {
    let mut packet = header(question.id, 1);
    write_name(&mut packet);
    push(&mut packet, &[TYPE_A, CLASS_IN]);
    record(&mut packet, CLASS_IN, address, TTL);
    packet
}

fn header(id: [u8; 2], questions: u16) -> Vec<u8> {
    let mut packet = id.to_vec();
    // An authoritative response with one answer.
    push(&mut packet, &[0x8400, questions, 1, 0, 0]);
    packet
}

fn record(packet: &mut Vec<u8>, class: u16, address: Ipv4Addr, ttl: u32) {
    write_name(packet);
    push(packet, &[TYPE_A, class]);
    packet.extend(ttl.to_be_bytes());
    push(packet, &[4]);
    packet.extend(address.octets());
}

fn write_name(packet: &mut Vec<u8>) {
    for label in HOST.split('.') {
        packet.extend(u8::try_from(label.len()));
        packet.extend(label.as_bytes());
    }
    packet.push(0);
}

fn push(packet: &mut Vec<u8>, words: &[u16]) {
    packet.extend(words.iter().flat_map(|word| word.to_be_bytes()));
}

fn word(packet: &[u8], at: usize) -> Option<u16> {
    let bytes = packet.get(at..at + 2)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

/// Whether the name at `start` is [`HOST`], and where the name ends. A pointer
/// may only lead further back than the last one, so reading always ends.
fn name(packet: &[u8], start: usize) -> Option<(bool, usize)> {
    let mut wanted = HOST.split('.');
    let (mut at, mut back, mut end) = (start, start, None);
    let (mut same, mut read) = (true, 0);
    loop {
        let length = *packet.get(at)?;
        match length {
            0 => return Some((same && wanted.next().is_none(), end.unwrap_or(at + 1))),
            1..=63 => {
                let next = at + 1 + usize::from(length);
                let label = packet.get(at + 1..next)?;
                same &= wanted
                    .next()
                    .is_some_and(|wanted| label.eq_ignore_ascii_case(wanted.as_bytes()));
                read += label.len() + 1;
                if read >= NAME_BYTES {
                    return None;
                }
                at = next;
            }
            0xC0.. => {
                end.get_or_insert(at + 2);
                at = usize::from(word(packet, at)? & 0x3FFF);
                if at >= back {
                    return None;
                }
                back = at;
            }
            _ => return None,
        }
    }
}
