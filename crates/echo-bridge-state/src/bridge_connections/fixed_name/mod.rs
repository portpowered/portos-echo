//! The fixed sign-in name, `portos-echo.local` (GPT-Live 1.2 design, section
//! 6.3). Some services take only a return address that never changes. While
//! such a sign-in waits, the Echo answers the name over multicast DNS with its
//! Wi-Fi address; the boot firewall opens the port because the bridge holds it.
//! `way_back.rs` decides which sign-ins use the name.
mod packet;
#[cfg(test)]
mod tests;
mod way_back;

pub(crate) use packet::HOST;
pub(crate) use way_back::{Callback, NameOptions, WayBack};

use crate::Error;
use rustix::net::{AddressFamily, SocketFlags, SocketType, bind, socket_with, sockopt};
use std::{
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    sync::Arc,
    time::Duration,
};
use tokio::{net::UdpSocket, sync::oneshot, task::JoinHandle, time::Instant};

/// Where the Echo is on Wi-Fi now.
pub(crate) type Address = Arc<dyn Fn() -> Result<String, Error> + Send + Sync>;

/// One more than the largest packet read: a full buffer is an oversized packet.
const PACKET_BYTES: usize = 1501;
/// The group hears one answer at most this often (RFC 6762, section 6).
const PACE: Duration = Duration::from_secs(1);
/// Answers to single askers in the same time.
const UNICAST_PER_PACE: u32 = 10;

/// Answers the name until it is closed or dropped, and then takes it back.
pub(crate) struct Responder {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl Responder {
    /// Answer on `group`, on the interface that has the Echo's address now.
    pub(crate) fn open(group: SocketAddrV4, address: Address) -> Result<Self, Error> {
        let interface = ipv4(&address).ok_or(Error::Unavailable)?;
        let socket = join(group, interface).map_err(|_| Error::Unavailable)?;
        let socket = UdpSocket::from_std(socket).map_err(|_| Error::Unavailable)?;
        let (stop, stopped) = oneshot::channel();
        let voice = Voice {
            socket,
            group,
            address,
            last: interface,
            pace: Pace::default(),
        };
        Ok(Self {
            stop,
            task: tokio::spawn(voice.serve(stopped)),
        })
    }

    /// Take the name back and wait until the port is released.
    pub(crate) async fn close(self) {
        drop(self.stop);
        let _ = self.task.await;
    }
}

fn ipv4(address: &Address) -> Option<Ipv4Addr> {
    address().ok()?.parse().ok()
}

/// A socket on the group's address, not on every address: it gets what is sent
/// to the group and nothing that is meant for Android's own responder, which
/// may hold the same port.
fn join(group: SocketAddrV4, interface: Ipv4Addr) -> rustix::io::Result<std::net::UdpSocket> {
    let flags = SocketFlags::CLOEXEC | SocketFlags::NONBLOCK;
    let socket = socket_with(AddressFamily::INET, SocketType::DGRAM, flags, None)?;
    sockopt::set_socket_reuseaddr(&socket, true)?;
    // Not every kernel allows it, and the first option alone may be enough.
    let _ = sockopt::set_socket_reuseport(&socket, true);
    sockopt::set_ip_add_membership(&socket, group.ip(), &interface)?;
    sockopt::set_ip_multicast_if(&socket, &interface)?;
    sockopt::set_ip_multicast_ttl(&socket, 255)?;
    bind(&socket, &group)?;
    Ok(socket.into())
}

struct Voice {
    socket: UdpSocket,
    group: SocketAddrV4,
    address: Address,
    /// The address last answered, which the goodbye takes back.
    last: Ipv4Addr,
    pace: Pace,
}

impl Voice {
    async fn serve(mut self, mut stopped: oneshot::Receiver<()>) {
        let mut packet = [0; PACKET_BYTES];
        loop {
            tokio::select! {
                biased;
                _ = &mut stopped => break,
                got = self.socket.recv_from(&mut packet) => {
                    let Ok((length, SocketAddr::V4(asker))) = got else { break };
                    if length < PACKET_BYTES {
                        self.hear(&packet[..length], asker).await;
                    }
                }
            }
        }
        let goodbye = packet::answer(self.last, 0);
        let _ = self.socket.send_to(&goodbye, self.group).await;
    }

    async fn hear(&mut self, packet: &[u8], asker: SocketAddrV4) {
        let Some(question) = packet::question(packet) else {
            return;
        };
        let plain = asker.port() != self.group.port();
        let alone = plain || question.unicast;
        let Some(address) = ipv4(&self.address).filter(|_| self.pace.allows(alone, Instant::now())) else {
            return;
        };
        self.last = address;
        let answer = if plain {
            packet::plain_answer(&question, address)
        } else {
            packet::answer(address, packet::TTL)
        };
        let to = if alone { asker } else { self.group };
        let _ = self.socket.send_to(&answer, to).await;
    }
}

/// What was answered in the current second.
#[derive(Default)]
struct Pace {
    since: Option<Instant>,
    alone: u32,
    group: u32,
}

impl Pace {
    fn allows(&mut self, alone: bool, now: Instant) -> bool {
        if self.since.is_none_or(|since| now >= since + PACE) {
            *self = Self {
                since: Some(now),
                ..Self::default()
            };
        }
        let (count, most) = if alone {
            (&mut self.alone, UNICAST_PER_PACE)
        } else {
            (&mut self.group, 1)
        };
        *count += 1;
        *count <= most
    }
}
