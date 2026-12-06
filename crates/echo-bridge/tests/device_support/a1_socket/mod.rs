//! T3 through the shipped bridge CLI and its copied hassmic role.

use super::*;
use echo_contracts::wyoming::{Decoder, Event};
use std::{
    collections::VecDeque,
    fs,
    future::Future,
    io,
    os::unix::fs::{MetadataExt, symlink},
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::{UnixListener, UnixStream},
    time::timeout,
};

mod duplex;
mod fixture;
mod stall;
use fixture::{Fixture, TCP, isolated, listener_counts, reject_terminal_components};

const LIMIT: Duration = Duration::from_secs(6);

#[tokio::test]
#[ignore = "T3 uses prebuilt Linux bridge and a private loopback namespace"]
async fn t3_a1_socket_conflicts_leave_existing_entries() {
    isolated("t3_a1_socket_conflicts_leave_existing_entries", async {
        let setup = Fixture::new();
        fs::write(&setup.socket, b"preserve").unwrap();
        let old = identity(&setup.socket);
        reject_endpoint(&setup, "conflicting Wyoming endpoint entry").await;
        assert_eq!(identity(&setup.socket), old);
        assert_eq!(fs::read(&setup.socket).unwrap(), b"preserve");
        let target = setup.socket.with_extension("target");
        fs::rename(&setup.socket, &target).unwrap();
        symlink(&target, &setup.socket).unwrap();
        reject_endpoint(&setup, "conflicting Wyoming endpoint entry").await;
        assert_eq!(fs::read_link(&setup.socket).unwrap(), target);
        assert_eq!(identity(&target), old);
        fs::remove_file(&setup.socket).unwrap();
        let outside = UnixListener::bind(&setup.socket).unwrap();
        let external = identity(&setup.socket);
        reject_endpoint(&setup, "Wyoming listener is live").await;
        assert_eq!(identity(&setup.socket), external);
        assert_eq!(listener_counts(&setup.socket), (1, 0));
        drop(outside);
        fs::remove_file(&setup.socket).unwrap();
        assert_full_backlog_preserved(&setup).await;
        writeln!(
            io::stdout(),
            "file, symlink and external listener preserved; full Unix backlog refused reclamation; no TCP bind"
        )
        .unwrap();
    })
    .await;
}

async fn assert_full_backlog_preserved(setup: &Fixture) {
    let listener = tokio::net::UnixSocket::new_stream().unwrap();
    listener.bind(&setup.socket).unwrap();
    let _listener = listener.listen(0).unwrap();
    let _pending = timeout(LIMIT, UnixStream::connect(&setup.socket))
        .await
        .unwrap()
        .unwrap();
    let inode = identity(&setup.socket);
    reject_endpoint(setup, &io::Error::from(rustix::io::Errno::AGAIN).to_string()).await;
    assert_eq!(identity(&setup.socket), inode);
    assert_eq!(listener_counts(&setup.socket), (1, 0));
}

#[tokio::test]
#[ignore = "T3 uses prebuilt Linux bridge and a private loopback namespace"]
async fn t3_a1_socket_discovery_and_option_errors() {
    isolated("t3_a1_socket_discovery_and_option_errors", async {
        let setup = Fixture::new();
        let path = setup.socket.to_str().unwrap();
        let unix = setup.device().args(["-S", "--wyoming-socket", path]).output().await.unwrap();
        assert_eq!((unix.status.code(), unix.stdout, unix.stderr), (Some(0), vec![], vec![]));
        assert_eq!(fs::read_dir(setup.socket.parent().unwrap()).unwrap().count(), 0);
        assert_eq!(listener_counts(&setup.socket), (0, 0));
        let tcp = setup.device().arg("-S").output().await.unwrap();
        assert_eq!(tcp.status.code(), Some(0));
        assert_eq!(tcp.stderr, b"");
        assert_eq!(String::from_utf8(tcp.stdout).unwrap(), concat!(
            "<?xml version=\"1.0\" standalone='no'?>\n<!DOCTYPE service-group SYSTEM \"avahi-service.dtd\">\n",
            "<service-group>\n  <name replace-wildcards=\"yes\">Lab-Sat %h</name>\n",
            "  <service><type>_wyoming._tcp</type><port>16700</port></service>\n</service-group>\n"
        ));
        for args in [vec!["--wyoming-socket"], vec!["--wyoming-socket", "relative"], vec!["--wyoming-socket", path, "--wyoming-socket", path]] {
            let result = setup.device().args(args).output().await.unwrap();
            assert_eq!(result.status.code(), Some(2));
            assert_eq!(result.stdout, b"");
            assert!(String::from_utf8(result.stderr).unwrap().contains("--wyoming-socket"));
        }
        reject_terminal_components(&setup).await;
        assert_eq!(fs::read_dir(setup.socket.parent().unwrap()).unwrap().count(), 0);
        assert_eq!(listener_counts(&setup.socket), (0, 0));
        writeln!(io::stdout(), "-S Unix stdout=0 bytes; TCP discovery retains exact XML and port=16700; terminal dot paths exit=2 in device startup and discovery with zero endpoint entries").unwrap();
    }).await;
}

async fn reject_endpoint(setup: &Fixture, expected: &str) {
    let duplicate = timeout(
        LIMIT,
        setup.device().arg("--wyoming-socket").arg(&setup.socket).output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(duplicate.status.code(), Some(1));
    assert!(String::from_utf8(duplicate.stderr).unwrap().contains(expected));
}

fn identity(path: &Path) -> (u64, u64) {
    let metadata = path.symlink_metadata().unwrap();
    (metadata.dev(), metadata.ino())
}

struct Peer<T> {
    io: T,
    decoder: Decoder,
    backlog: VecDeque<Event>,
}

impl<T: AsyncRead + AsyncWrite + Unpin> Peer<T> {
    fn new(io: T) -> Self {
        Self {
            io,
            decoder: Decoder::new(),
            backlog: VecDeque::new(),
        }
    }

    async fn send(&mut self, kind: &str) {
        self.io
            .write_all(format!("{{\"type\":\"{kind}\"}}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn next(&mut self, kind: &str) -> Event {
        let event = self.read().await;
        assert_eq!(event.header.r#type, kind);
        event
    }

    async fn read(&mut self) -> Event {
        timeout(LIMIT, async {
            let mut bytes = [0; 2048];
            loop {
                if let Some(event) = self.backlog.pop_front() {
                    return event;
                }
                let count = self.io.read(&mut bytes).await.unwrap();
                assert_ne!(count, 0, "Wyoming EOF before frame");
                self.backlog.extend(self.decoder.feed(&bytes[..count]).unwrap());
            }
        })
        .await
        .unwrap()
    }
}
